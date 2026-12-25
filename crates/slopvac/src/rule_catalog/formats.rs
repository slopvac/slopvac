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

use slopvac_agents::recipe::Policy;
use slopvac_config::LoadedConfig;
use slopvac_engine::{BinaryExtractor, CodeScorer, CodeTagger, Engine, EngineError, HookFailure};
use slopvac_extract::{BinaryFormat, Deadline, Extractor, Failure, Family, Reply};
use slopvac_plugin_loader::{BINARY_EXTRACTOR_KIND, Packs};
use slopvac_plugins::RunBudget;
use slopvac_plugins::lock::Lockfile;

use super::Purpose;
use super::messages::{ClaimantLabel, RuleCatalogError};
use crate::errors::CliError;
use crate::output::PluginFormat;
use crate::plugin_fixers::{Fixers, PluginFixer};
use crate::plugin_hooks::{PluginScorer, PluginTagger};
use crate::plugin_host::{self, ExpectedLaunch, PluginHost, Reporter, Route, RouteKind};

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
    /// The reporter that `--format plugin:<plugin>:<hook>` selects.
    reporter: Option<PluginFormat>,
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
        // An options-only `[hooks.options]` table keeps the config so the options check refuses it.
        let has_options = config.files.iter().flat_map(|f| f.settings.iter()).any(|s| {
            matches!(s.path.as_slice(), [hooks, options, ..] if hooks == "hooks" && options == "options")
        });
        let config = (!entries.is_empty() || !hooks.is_empty() || has_options)
            .then(|| Arc::new(config.clone()));
        Self {
            entries,
            hooks,
            config,
            offline: false,
            reporter: None,
        }
    }

    /// This table for a run whose `--format` selects the reporter `reporter`, which the run
    /// checks and starts a host for, though `lint` calls no other reporter.
    #[must_use]
    pub(crate) fn with_reporter(mut self, reporter: Option<PluginFormat>) -> Self {
        self.reporter = reporter;
        self
    }

    /// Whether `route` is the reporter that the run selected.
    fn selects(&self, route: &Route) -> bool {
        route.kind == RouteKind::Reporter
            && self
                .reporter
                .as_ref()
                .is_some_and(|r| r.plugin == route.plugin && r.hook == route.hook)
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
                rules: Vec::new(),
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
    reporter: Option<Reporter>,
    fixers: Arc<Fixers>,
    /// Every host of the run's routes, finished when the run ends.
    hosts: Vec<Arc<PluginHost>>,
    /// The whole-run budget that the hosts draw on.
    budget: Option<Arc<RunBudget>>,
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
            .field("reporter", &self.reporter)
            .field("fixers", &self.fixers.entries.len())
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
    ///
    /// `lock` is the lock that the load of `packs` checked their manifests against. Each
    /// preflight reads the plugin's entry from it, not from the project's lock again, so the
    /// manifest whose declarations approved the routes and the launch that the host pins come
    /// from one lock entry (config.md, section 1.3.5).
    pub(crate) fn new(
        packs: Option<&Packs>,
        lock: Option<&Lockfile>,
        map: &FormatMap,
        purpose: Purpose,
    ) -> Result<Self, CliError> {
        Self::with_preflight(packs, map, purpose, &|plugin| match lock {
            Some(lock) => plugin_host::preflight(plugin, lock, map.config(), map.is_offline()),
            // A route reaches a plugin only through a loaded manifest, and a load reads a lock,
            // so this is a defect: the route is refused rather than checked against another read.
            None => Err(CliError::from(RuleCatalogError::RulesUnavailable {
                detail: "no lock was checked for a routed plugin".to_owned(),
            })),
        })
    }

    /// [`Self::new`] with the preflight of one routed plugin supplied, so a test can name the
    /// refusal of the trust gate, which reads the user's trust store.
    fn with_preflight(
        packs: Option<&Packs>,
        map: &FormatMap,
        purpose: Purpose,
        preflight: &dyn Fn(&str) -> Result<ExpectedLaunch, CliError>,
    ) -> Result<Self, CliError> {
        let claims = claims(packs);
        let mut routing = Self::default();
        if let Some(selected) = &map.reporter {
            plugin_host::check_selected(&map.hooks, selected)?;
        }
        if let Some(config) = map.config() {
            plugin_host::check_options(config, &map.hooks)?;
        }
        plugin_host::check_suffixes(&map.hooks)?;
        plugin_host::check_scorers(&map.hooks)?;
        plugin_host::check_claims(&map.hooks, packs)?;
        for mapped in &map.entries {
            let claimants = claims
                .get(mapped.format.as_str())
                .map_or_default(|(_, c)| c.iter().collect::<Vec<_>>());
            if !claimants.iter().any(|c| c.is(&mapped.plugin, &mapped.hook)) {
                return Err(unclaimed(mapped, &claimants));
            }
        }
        let (hosts, budget) = hosts(map, preflight)?;
        if purpose == Purpose::Match {
            plugin_host::check_called(&map.hooks)?;
        }
        routing.reporter = reporter(map, &hosts).map(|r| r.with_budget(Arc::clone(&budget)));
        routing.hosts = hosts.values().cloned().collect();
        routing.budget = Some(budget);
        for mapped in &map.entries {
            let claimants = claims
                .get(mapped.format.as_str())
                .map_or_default(|(_, c)| c.iter().collect::<Vec<_>>());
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
        let mut fixers = Vec::new();
        for route in &map.hooks {
            let Some(host) = hosts.get(&route.plugin) else {
                continue;
            };
            match route.kind {
                RouteKind::Tagger => {
                    let declared = plugin_host::declared(packs, route)
                        .map_or_default(|d| d.tags.iter().cloned().collect());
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
                RouteKind::Fixer => fixers.push(PluginFixer {
                    host: Arc::clone(host),
                    hook: route.hook.clone(),
                    label: route.label(),
                    rules: route.rules.clone(),
                }),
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
        routing.fixers = Arc::new(fixers_of(map, fixers));
        for (format, claimants) in claims.into_values() {
            if claimants.len() > 1 && map.get(format).is_none() {
                let labels = claimants.iter().map(Claimant::label).collect();
                routing.ambiguous.push((format, labels));
            }
        }
        Ok(routing)
    }

    /// The fixers of `[[hooks.fixers]]`, in config order.
    pub(crate) fn fixers(&self) -> Arc<Fixers> {
        Arc::clone(&self.fixers)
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

    /// The run is over: shut down and drain every host of these routes but the selected
    /// reporter's, which renders after the run and finishes then ([`Reporter::finish`]). The
    /// failures that the shutdowns found, the whole-run budget's breach included.
    pub(crate) fn finish(&self) -> Vec<CliError> {
        let violations = self
            .hosts
            .iter()
            .filter(|host| !self.reporter.as_ref().is_some_and(|r| r.served_by(host)))
            .filter_map(|host| host.finish())
            .collect::<Vec<_>>();
        plugin_host::finished(violations, self.budget.as_deref())
    }

    /// The reporter that the run's `--format` selected, ready to render.
    pub(crate) fn reporter(&self) -> Option<Reporter> {
        self.reporter.clone()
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

/// The reporter that `--format plugin:<plugin>:<hook>` selects, with its options, when its
/// plugin has a host.
fn reporter(map: &FormatMap, hosts: &BTreeMap<String, Arc<PluginHost>>) -> Option<Reporter> {
    let selected = map.reporter.as_ref()?;
    let host = hosts.get(&selected.plugin)?;
    let options = map.config().map_or_else(
        || serde_json::Value::Object(serde_json::Map::new()),
        |config| plugin_host::reporter_options(config, &selected.key()),
    );
    Some(Reporter::new(
        Arc::clone(host),
        &selected.plugin,
        &selected.hook,
        options,
    ))
}

/// The fixers `entries`, with the policy that protects the root config and its `extends`
/// graph from them.
fn fixers_of(map: &FormatMap, entries: Vec<PluginFixer>) -> Fixers {
    let protected = map.config().map_or_default(LoadedConfig::dependencies);
    Fixers {
        entries,
        policy: Policy::new(Vec::new(), protected),
        root: map.config().map(|config| config.root.clone()),
    }
}

/// The code plugins that a route of `map` reaches through `lint`, each once. A plugin that only
/// the selected reporter reaches does not count: its host starts at delivery.
fn lint_host_count(map: &FormatMap) -> usize {
    map.routes()
        .iter()
        .filter(|route| route.kind.lint_calls())
        .map(|route| route.plugin.as_str())
        .collect::<std::collections::BTreeSet<_>>()
        .len()
}

/// One host for each plugin that a route of the run reaches through `lint`, after its
/// preflight: the routes of a plugin share its host, so it starts once per run at most. Every
/// host draws on one whole-run output budget, so what all plugins of the run send is bounded
/// together, and a breach by one stops the others (threat model P3). A plugin
/// whose routes `lint` never calls, such as a reporter, is checked when its command selects it.
///
/// # Errors
/// `config-budget-exceeded` for a config that routes the hooks of more code plugins than
/// [`MAX_LIVE_HOSTS`](crate::engine::plugin_sets::MAX_LIVE_HOSTS) allows, before any preflight;
/// then the first preflight refusal, in plugin order.
fn hosts(
    map: &FormatMap,
    preflight: &dyn Fn(&str) -> Result<ExpectedLaunch, CliError>,
) -> Result<(BTreeMap<String, Arc<PluginHost>>, Arc<RunBudget>), CliError> {
    let mut routed: BTreeMap<String, Vec<(slopvac_plugins::HookKind, String)>> = BTreeMap::new();
    let every = map.routes();
    for route in every
        .iter()
        .filter(|r| r.kind.lint_calls() || map.selects(r))
    {
        routed
            .entry(route.plugin.clone())
            .or_default()
            .push((route.kind.hook_kind(), route.hook.clone()));
    }
    crate::engine::plugin_sets::check_live_hosts(map.config(), lint_host_count(map))?;
    let mut hosts = BTreeMap::new();
    let budget: Arc<RunBudget> = Arc::default();
    for (plugin, hooks) in routed {
        let expected = preflight(&plugin)?;
        let host = PluginHost::for_plugin(
            plugin.clone(),
            hooks,
            map.config.clone(),
            map.offline,
            expected,
            Arc::clone(&budget),
        );
        hosts.insert(plugin, Arc::new(host));
    }
    Ok((hosts, budget))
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

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::path::Path;

    use slopvac_plugin_loader::Limits;

    use super::*;
    use crate::rule_catalog::Catalog as RuleCatalog;

    /// The manifest of the plugin `acme`: two reporters and a tagger.
    const MANIFEST: &str = "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\n\
        slopvac_api = 1\nkind = \"code\"\n[provides]\n[plugin]\ncommand = \"bin/reporter\"\n\
        args = []\nnetwork = false\n\
        hooks = [{ kind = \"reporter\", id = \"html\" }, { kind = \"reporter\", id = \"other\" }, \
        { kind = \"tagger\", id = \"sentinel\", tags = [\"acme-sentinel\"] }]\n\
        features = { required = [], optional = [] }\n";

    fn packs(dir: &Path) -> Packs {
        std::fs::write(dir.join("slopvac-plugin.toml"), MANIFEST).unwrap();
        let built_in = RuleCatalog::load().unwrap();
        Packs::with_dir_within(dir, Limits::default(), &[], &built_in.built_in()).unwrap()
    }

    /// The map of a run over the config `hooks` (the text of the `[hooks]` table) whose
    /// `--format` is `selector`.
    fn map(dir: &Path, hooks: &str, selector: &str) -> FormatMap {
        let config = slopvac_config::load_text(
            &dir.join("slopvac.toml"),
            "slopvac.toml",
            format!("schema_version = 3\n{hooks}"),
            crate::lint_settings::presets(),
        )
        .expect("the config loads");
        FormatMap::of(Some(&config)).with_reporter(PluginFormat::parse(selector))
    }

    fn code(routing: Result<Routing, CliError>) -> Option<&'static str> {
        routing.err().map(|e| e.code)
    }

    /// A preflight that passes and records the plugins it saw.
    fn passing(
        seen: &RefCell<Vec<String>>,
    ) -> impl Fn(&str) -> Result<ExpectedLaunch, CliError> + '_ {
        move |plugin| {
            seen.borrow_mut().push(plugin.to_owned());
            Ok(ExpectedLaunch::unstarted(plugin))
        }
    }

    #[rstest::rstest]
    #[case::no_hooks_table("", "plugin:acme:html")]
    #[case::empty_list("[hooks]\nreporters = []\n", "plugin:acme:html")]
    #[case::other_reporter_listed("[hooks]\nreporters = [\"acme:other\"]\n", "plugin:acme:html")]
    #[case::listed_as_tagger("[hooks]\ntaggers = [\"acme:sentinel\"]\n", "plugin:acme:sentinel")]
    #[case::unlisted_plugin("[hooks]\nreporters = [\"acme:html\"]\n", "plugin:nobody:html")]
    fn an_unlisted_reporter_pick_is_hook_not_allowed_before_any_preflight(
        #[case] hooks: &str,
        #[case] selector: &str,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let packs = packs(dir.path());
        let seen = RefCell::new(Vec::new());

        let routing = Routing::with_preflight(
            Some(&packs),
            &map(dir.path(), hooks, selector),
            Purpose::Match,
            &passing(&seen),
        );

        assert_eq!(code(routing), Some("hook-not-allowed"));
        assert!(seen.borrow().is_empty());
    }

    #[rstest::rstest]
    #[case::tagger_kind("sentinel")]
    #[case::undeclared("nope")]
    fn a_listed_reporter_the_manifest_does_not_claim_is_config_hook_unclaimed(#[case] hook: &str) {
        let dir = tempfile::tempdir().unwrap();
        let packs = packs(dir.path());
        let seen = RefCell::new(Vec::new());

        let routing = Routing::with_preflight(
            Some(&packs),
            &map(
                dir.path(),
                &format!("[hooks]\nreporters = [\"acme:{hook}\"]\n"),
                &format!("plugin:acme:{hook}"),
            ),
            Purpose::Match,
            &passing(&seen),
        );

        assert_eq!(code(routing), Some("config-hook-unclaimed"));
        assert!(seen.borrow().is_empty());
    }

    #[test]
    fn a_plugin_that_no_pack_loads_leaves_its_reporter_unclaimed() {
        let dir = tempfile::tempdir().unwrap();
        let seen = RefCell::new(Vec::new());

        let routing = Routing::with_preflight(
            None,
            &map(
                dir.path(),
                "[hooks]\nreporters = [\"acme:html\"]\n",
                "plugin:acme:html",
            ),
            Purpose::Match,
            &passing(&seen),
        );

        assert_eq!(code(routing), Some("config-hook-unclaimed"));
    }

    #[test]
    fn the_selected_reporter_plugin_is_preflighted_and_its_refusal_keeps_its_code() {
        let dir = tempfile::tempdir().unwrap();
        let packs = packs(dir.path());
        let seen = RefCell::new(Vec::new());
        let untrusted = |plugin: &str| {
            seen.borrow_mut().push(plugin.to_owned());
            Err(CliError::new("plugin-untrusted", "refused".to_owned()))
        };

        let routing = Routing::with_preflight(
            Some(&packs),
            &map(
                dir.path(),
                "[hooks]\nreporters = [\"acme:html\"]\n",
                "plugin:acme:html",
            ),
            Purpose::Match,
            &untrusted,
        );

        assert_eq!(code(routing), Some("plugin-untrusted"));
        assert_eq!(*seen.borrow(), ["acme"]);
    }

    #[test]
    fn a_listed_reporter_that_no_command_selects_is_not_preflighted() {
        let dir = tempfile::tempdir().unwrap();
        let packs = packs(dir.path());
        let seen = RefCell::new(Vec::new());

        let routing = Routing::with_preflight(
            Some(&packs),
            &map(dir.path(), "[hooks]\nreporters = [\"acme:html\"]\n", "json"),
            Purpose::Describe,
            &passing(&seen),
        )
        .unwrap();

        assert!(routing.reporter().is_none());
        assert!(seen.borrow().is_empty());
    }

    #[test]
    fn a_selected_listed_reporter_of_a_passing_plugin_is_ready_to_render() {
        let dir = tempfile::tempdir().unwrap();
        let packs = packs(dir.path());
        let seen = RefCell::new(Vec::new());

        let routing = Routing::with_preflight(
            Some(&packs),
            &map(
                dir.path(),
                "[hooks]\nreporters = [\"acme:html\"]\n",
                "plugin:acme:html",
            ),
            Purpose::Match,
            &passing(&seen),
        )
        .unwrap();

        assert!(routing.reporter().is_some());
        assert_eq!(*seen.borrow(), ["acme"]);
    }

    /// The taggers `p0:t` to `p{n-1}:t` as a `[hooks]` table.
    fn taggers(n: usize) -> String {
        let list: Vec<String> = (0..n).map(|i| format!("\"p{i}:t\"")).collect();
        format!("taggers = [{}]\n", list.join(", "))
    }

    #[test]
    fn each_plugin_a_lint_route_reaches_counts_once_toward_the_host_limit() {
        let dir = tempfile::tempdir().unwrap();
        let hooks = format!("[hooks]\n{}scorers = [{{ hook = \"p0:s\" }}]\n", taggers(9));

        assert_eq!(lint_host_count(&map(dir.path(), &hooks, "json")), 9);
    }

    #[test]
    fn a_plugin_only_the_selected_reporter_reaches_does_not_count_toward_the_host_limit() {
        let dir = tempfile::tempdir().unwrap();
        let hooks = format!("[hooks]\n{}reporters = [\"r:html\"]\n", taggers(8));

        assert_eq!(
            lint_host_count(&map(dir.path(), &hooks, "plugin:r:html")),
            8
        );
    }

    /// A project whose config lists the code plugin `acme` from `plugins/<dir>`, with its
    /// selected reporter `acme:html`, for the pinned-lock cases below.
    #[cfg(unix)]
    mod pinned {
        use std::fs;
        use std::os::unix::fs::PermissionsExt;
        use std::path::{Path, PathBuf};

        use crate::env::MapEnv;
        use crate::rule_catalog::{Purpose, RunPlugins, test_seam, test_trust};

        /// Write the plugin `acme` at `plugins/<dir>` of `root`, declaring the reporter `html`
        /// and the tagger `t` with the tag `tag`, and return the lock entry that pins it there.
        pub(super) fn plugin(root: &Path, dir: &str, tag: &str) -> String {
            let plugin = root.join("plugins").join(dir);
            fs::create_dir_all(plugin.join("bin")).unwrap();
            fs::write(
                plugin.join("slopvac-plugin.toml"),
                format!(
                    "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
                     kind = \"code\"\n[provides]\n[plugin]\ncommand = \"bin/acme\"\nargs = []\n\
                     network = false\nhooks = [{{ kind = \"reporter\", id = \"html\" }}, \
                     {{ kind = \"tagger\", id = \"t\", tags = [\"{tag}\"] }}]\n\
                     features = {{ required = [], optional = [] }}\n"
                ),
            )
            .unwrap();
            let script = plugin.join("bin/acme");
            fs::write(&script, "#!/bin/sh\nexit 0\n").unwrap();
            fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
            fs::write(plugin.join(".slopvac-exec"), "bin/acme\n").unwrap();
            let digest = slopvac_plugins::extract::tree_hash_as(
                &plugin,
                slopvac_plugins::extract::ExecSource::Modes,
            )
            .unwrap();
            format!(
                "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nkind = \"code\"\n\
                 version = \"1.0.0\"\nslopvac_api = 1\nsource = \"plugins/{dir}\"\n\
                 digest = \"{digest}\"\n"
            )
        }

        pub(super) struct Project {
            pub(super) dir: tempfile::TempDir,
        }

        impl Project {
            pub(super) fn root(&self) -> PathBuf {
                fs::canonicalize(self.dir.path()).unwrap()
            }

            pub(super) fn lock_path(&self) -> PathBuf {
                self.root().join(".slopvac/plugins.lock")
            }

            /// A project with the config listing `acme` at `plugins/a`, and the lock `lock`.
            pub(super) fn new() -> Self {
                let project = Self {
                    dir: tempfile::tempdir().unwrap(),
                };
                let root = project.root();
                fs::create_dir_all(root.join(".slopvac")).unwrap();
                fs::write(
                    root.join("slopvac.toml"),
                    "schema_version = 3\n[[plugins]]\nid = \"acme\"\nsource = \"plugins/a\"\n\
                     [hooks]\nreporters = [\"acme:html\"]\n",
                )
                .unwrap();
                project
            }

            pub(super) fn config(&self) -> std::sync::Arc<slopvac_config::LoadedConfig> {
                slopvac_config::Discovery::new(crate::lint_settings::presets())
                    .nearest(&self.root())
                    .unwrap()
                    .expect("the project's config")
            }

            /// The per-user directories of this project, with `trust` as `SLOPVAC_TRUST`.
            pub(super) fn env(&self, trust: &str) -> MapEnv {
                let home = self.root().join("home");
                let (data, state) = (home.join("data"), home.join("state"));
                MapEnv::new(
                    &[
                        ("XDG_DATA_HOME", data.to_str().unwrap()),
                        ("XDG_STATE_HOME", state.to_str().unwrap()),
                        ("SLOPVAC_TRUST", trust),
                    ],
                    false,
                )
            }

            /// The launch trust hash of the plugin the current lock pins.
            pub(super) fn launch_hash(&self, config: &slopvac_config::LoadedConfig) -> String {
                let env = self.env("");
                crate::run::with_plugin_runner(true, &env, &self.root(), Some(config), |r, l| {
                    let locked = r.locked_code("acme").unwrap();
                    let (plugin, spec) = l.try_load(&locked).unwrap();
                    Ok(r.trust_state(&plugin, spec).unwrap().0.to_string())
                })
                .unwrap()
            }
        }

        /// Run `f` with this project's directories and `trust` trusted.
        pub(super) fn trusted<T>(project: &Project, trust: &str, f: impl FnOnce() -> T) -> T {
            test_seam::with(project.env(trust), None, || test_trust::with(trust, f))
        }

        /// The checked load of the project's plugins under the lock on disk, and that lock.
        pub(super) fn load(
            plugins: &RunPlugins,
        ) -> (
            slopvac_plugin_loader::Packs,
            slopvac_plugins::lock::Lockfile,
        ) {
            let core = crate::rule_catalog::Catalog::load_for(Purpose::Match).unwrap();
            let lock = plugins.lock().unwrap();
            let packs = plugins
                .packs(
                    &lock,
                    &[],
                    &core.built_in(),
                    &mut slopvac_plugin_loader::Budget::new(Purpose::Match.limits()),
                )
                .map_err(|r| r.error.code)
                .unwrap();
            (packs, lock)
        }
    }

    /// A `plugins sync` after the catalogue checked the manifests against lock A, and before
    /// the preflight, swaps in lock B: another trusted version of `acme`, from another tree,
    /// with other claims. The preflight checks the entry of lock A, so the host is pinned to A,
    /// and its start finds lock B and refuses with `plugin-lock-changed` before any spawn. A
    /// preflight that read the lock again would pin B and start it.
    #[cfg(unix)]
    #[test]
    fn a_lock_swapped_after_the_catalogue_load_refuses_the_start_as_changed() {
        let project = pinned::Project::new();
        let root = project.root();
        let lock_a = pinned::plugin(&root, "a", "acme-a");
        let lock_b = pinned::plugin(&root, "b", "acme-b");
        std::fs::write(project.lock_path(), &lock_b).unwrap();
        let config = project.config();
        let hash_b = project.launch_hash(&config);
        std::fs::write(project.lock_path(), &lock_a).unwrap();
        let hash_a = project.launch_hash(&config);
        assert_ne!(hash_a, hash_b, "the two versions differ");
        let trust = format!("{hash_a},{hash_b}");
        let plugins = crate::rule_catalog::RunPlugins::of(Some(&config))
            .unwrap()
            .offline(true);
        let map = FormatMap::of(Some(&config))
            .offline(true)
            .with_reporter(PluginFormat::parse("plugin:acme:html"));

        let rendered = pinned::trusted(&project, &trust, || {
            let (packs, lock) = pinned::load(&plugins);
            std::fs::write(project.lock_path(), &lock_b).unwrap();
            let routing = Routing::new(Some(&packs), Some(&lock), &map, Purpose::Match)
                .map_err(|e| e.code)
                .expect("the routes check against lock A");
            routing
                .reporter()
                .expect("the selected reporter")
                .render(&serde_json::json!({}))
                .map_err(|e| e.code)
        });

        assert_eq!(rendered, Err("plugin-lock-changed"));
    }
}
