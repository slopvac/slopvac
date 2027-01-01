//! The plugin host and the route table of a run (config.md, section 1.3.4; plugin-protocol.md,
//! section 1).
//!
//! A code plugin's process starts only for a route: a hook that `[formats]`, `[review] provider`
//! or `[hooks]` names. The run builds its routes once, from the config and the manifests the
//! load read, before any document is linted, and checks each routed plugin before it can start:
//!
//! 1. the plugin is listed, locked and installed;
//! 2. its trust hash is authorized by `plugins trust` or `SLOPVAC_TRUST`, and not revoked;
//! 3. its manifest declares each routed hook with the kind and the claim the route needs;
//! 4. offline mode allows its launch.
//!
//! A failed check stops the command with its code and exit 2, and nothing is spawned. A
//! [`PluginHost`] then starts each plugin lazily, at its first request, through the verified-copy
//! launch of the trust gate, and serves every kind the run routes to that plugin. A timeout ends
//! the plugin for the rest of the run: every later request of any kind gets `plugin-timeout`,
//! and the host does not start it again.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use slopvac_config::LoadedConfig;
use slopvac_engine::HookFailure;
use slopvac_extract::{BinaryFormat, Reply};
use slopvac_plugin_loader::{
    BINARY_EXTRACTOR_KIND, EXTRACTOR_KIND, Plugins, RECIPE_KIND, TAGGER_KIND,
};
use slopvac_plugins::hooks::{Document, FindingsDocument, FixEdit, Segment, Tag as PluginTag};
use slopvac_plugins::trust::TrustState;
use slopvac_plugins::{
    HookKind, HostConfig, Plugin, PluginError, RunBudget, StderrLog, TrustTarget,
};

use crate::errors::CliError;
use crate::rule_catalog::messages::{
    HookClaimPhrase, HookFailurePhrase, HookSuffixRefusal, RuleCatalogError,
};

/// The code of a request to a plugin that a timeout ended earlier in the run.
const TIMEOUT: &str = "plugin-timeout";

/// The kind of hook a route reaches.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum RouteKind {
    /// A `[formats]` mapping to a plugin's `binary-extractor` hook.
    BinaryExtractor,
    /// `[hooks] taggers`.
    Tagger,
    /// `[hooks.extractors]`.
    Extractor,
    /// `[[hooks.scorers]]`.
    Scorer,
    /// `[[hooks.fixers]]`.
    Fixer,
    /// `[hooks] reporters`.
    Reporter,
    /// `[hooks] recipes`.
    Recipe,
}

impl RouteKind {
    /// The manifest kind of a hook this route may reach.
    pub(crate) const fn manifest_kind(self) -> &'static str {
        match self {
            Self::BinaryExtractor => BINARY_EXTRACTOR_KIND,
            Self::Tagger => TAGGER_KIND,
            Self::Extractor => EXTRACTOR_KIND,
            Self::Scorer => "scorer",
            Self::Fixer => "fixer",
            Self::Reporter => "reporter",
            Self::Recipe => RECIPE_KIND,
        }
    }

    /// The protocol kind of the hook.
    pub(crate) const fn hook_kind(self) -> HookKind {
        match self {
            Self::BinaryExtractor => HookKind::BinaryExtractor,
            Self::Tagger => HookKind::Tagger,
            Self::Extractor => HookKind::Extractor,
            Self::Scorer => HookKind::Scorer,
            Self::Fixer => HookKind::Fixer,
            Self::Reporter => HookKind::Reporter,
            Self::Recipe => HookKind::Recipe,
        }
    }

    /// Whether `lint` may call a hook of this kind, so its plugin is checked before a lint run.
    /// A reporter is checked when `--format` selects it, and a recipe when `setup` runs it.
    pub(crate) const fn lint_calls(self) -> bool {
        !matches!(self, Self::Reporter | Self::Recipe)
    }

    /// Whether slopvac calls a hook of this kind. A route of a kind it does not call yet stops
    /// the run with `config-hook-unsupported`, so no route is accepted and then ignored. Each
    /// slice of the hook-wiring epic removes its kinds here as it wires their consumer: S3
    /// the reporter, S4 the fixer and S6 the recipe. Every kind is wired as of S4; this stays
    /// the seam for a future kind.
    // One line per arm: `scripts/docs/capabilities.py` reads the arms to tell which kinds are wired.
    #[rustfmt::skip]
    pub(crate) const fn is_called(self) -> bool {
        match self {
            Self::BinaryExtractor
            | Self::Tagger
            | Self::Extractor
            | Self::Scorer
            | Self::Recipe
            | Self::Reporter
            | Self::Fixer => true,
        }
    }
}

/// One route of a run: a hook that an allowlist names, with the claim it needs and where the
/// config names it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Route {
    /// The kind of hook.
    pub(crate) kind: RouteKind,
    /// The plugin id, as the config writes it.
    pub(crate) plugin: String,
    /// The plugin-local hook id, as the config writes it.
    pub(crate) hook: String,
    /// The value the hook must claim: the format of a binary extractor, the suffix of an
    /// extractor. `None` for a kind whose route claims nothing.
    pub(crate) claim: Option<String>,
    /// The `min` of a scorer route.
    pub(crate) min: Option<f64>,
    /// The `rules` of a fixer route: rule ids and `<plugin>:*` patterns, as the config writes
    /// them. Empty for any other kind.
    pub(crate) rules: Vec<String>,
    /// The config key that names the hook, such as `hooks.taggers`.
    pub(crate) key: String,
    /// Where the config sets the key, as `<file>:<line>:<column>`, escaped for one line.
    pub(crate) place: String,
}

impl Route {
    /// `<plugin>:<hook>`, escaped for one line.
    pub(crate) fn label(&self) -> String {
        slopvac_sanitize::line(&format!("{}:{}", self.plugin, self.hook))
    }
}

/// How the route checks of one config show its config files: each file on disk that the run
/// shows inside the project, relative to the project root, as the run shows it; any other file
/// as the config names it. A nested config names its own file `slopvac.toml`, so without these
/// labels a refusal of its setting would point at the root config (config.md, section 1.4).
#[derive(Clone, Debug, Default)]
pub(crate) struct FileLabels(BTreeMap<String, String>);

impl FileLabels {
    /// The labels of the files of `config`, each shown by `shown`, the run's view of a path.
    pub(crate) fn of(config: &LoadedConfig, shown: &dyn Fn(&Path) -> String) -> Self {
        Self(
            config
                .files
                .iter()
                .filter_map(|file| {
                    let label = shown(file.resolved.as_deref()?);
                    (!label.starts_with(slopvac_fs::EXTERNAL))
                        .then(|| (file.display.clone(), label))
                })
                .collect(),
        )
    }

    /// The label of the config file that a setting names `file`.
    fn label<'a>(&'a self, file: &'a str) -> &'a str {
        self.0.get(file).map_or(file, String::as_str)
    }
}

/// Where `setting` comes from, as `<file>:<line>:<column>` with the file as `labels` shows it,
/// escaped for one line: a config file name can hold control characters, and the place reaches
/// stderr.
pub(crate) fn place_of(setting: &slopvac_config::Setting, labels: &FileLabels) -> String {
    let source = &setting.source;
    let file = source.file.as_deref().map(|file| labels.label(file));
    let place = match (file, source.line, source.column) {
        (Some(file), Some(line), Some(column)) => format!("{file}:{line}:{column}"),
        (Some(file), _, _) => file.to_owned(),
        _ => String::new(),
    };
    slopvac_sanitize::line(&place)
}

/// The `[hooks]` routes of `config`, in key order and, within a key, in list order. Each list
/// comes from the last layer that sets it, since a later layer replaces each list (config.md,
/// section 1.3.4). The config validator already refused a value that is not `<plugin>:<hook>`.
/// Each place shows its file as `labels` does.
pub(crate) fn hook_routes(config: &LoadedConfig, labels: &FileLabels) -> Vec<Route> {
    let mut routes = Vec::new();
    let split = |v: &serde_json::Value| -> Option<(String, String)> {
        let (plugin, hook) = v.as_str()?.split_once(':')?;
        Some((plugin.to_owned(), hook.to_owned()))
    };
    for (key, kind) in [
        ("taggers", RouteKind::Tagger),
        ("reporters", RouteKind::Reporter),
        ("recipes", RouteKind::Recipe),
    ] {
        let Some(setting) = config.project_setting(&["hooks", key]) else {
            continue;
        };
        for (plugin, hook) in setting
            .value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(split)
        {
            routes.push(Route {
                kind,
                plugin,
                hook,
                claim: None,
                min: None,
                rules: Vec::new(),
                key: format!("hooks.{key}"),
                place: place_of(setting, labels),
            });
        }
    }
    for (key, kind) in [("scorers", RouteKind::Scorer), ("fixers", RouteKind::Fixer)] {
        let Some(setting) = config.project_setting(&["hooks", key]) else {
            continue;
        };
        let entries = setting.value.as_array().into_iter().flatten();
        for (e, (plugin, hook)) in entries.filter_map(|e| Some((e, split(e.get("hook")?)?))) {
            routes.push(Route {
                kind,
                plugin,
                hook,
                claim: None,
                min: e.get("min").and_then(serde_json::Value::as_f64),
                rules: e
                    .get("rules")
                    .and_then(serde_json::Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|r| r.as_str().map(|r| slopvac_config::hook_rule(r).to_owned()))
                    .collect(),
                key: format!("hooks.{key}"),
                place: place_of(setting, labels),
            });
        }
    }
    // Each suffix is a key of its own, so each one keeps the place of the layer that set it.
    for setting in extractor_settings(config) {
        let Some(suffix) = setting.path.get(2) else {
            continue;
        };
        if let Some((plugin, hook)) = split(&setting.value) {
            routes.push(Route {
                kind: RouteKind::Extractor,
                plugin,
                hook,
                claim: Some(suffix.clone()),
                min: None,
                rules: Vec::new(),
                key: format!("hooks.extractors.{}", slopvac_sanitize::line(suffix)),
                place: place_of(setting, labels),
            });
        }
    }
    routes
}

/// The settings of `[hooks.extractors]`, one per suffix, each the last that a layer sets.
fn extractor_settings(config: &LoadedConfig) -> Vec<&slopvac_config::Setting> {
    let mut suffixes: BTreeSet<&str> = BTreeSet::new();
    for setting in config.files.iter().flat_map(|f| f.settings.iter()) {
        if let [hooks, extractors, suffix] = setting.path.as_slice()
            && hooks == "hooks"
            && extractors == "extractors"
        {
            suffixes.insert(suffix.as_str());
        }
    }
    suffixes
        .into_iter()
        .filter_map(|suffix| config.project_setting(&["hooks", "extractors", suffix]))
        .collect()
}

/// Refuse a `[hooks.options."<plugin>:<hook>"]` table for a hook that neither `reporters` nor
/// `recipes` lists: a table enables nothing (config.md, section 1.3.4). The refusal shows its
/// file as `labels` does.
///
/// # Errors
/// `config-hook-options-invalid` for the first such table, in key order.
pub(crate) fn check_options(
    config: &LoadedConfig,
    routes: &[Route],
    labels: &FileLabels,
) -> Result<(), CliError> {
    let selectable: BTreeSet<String> = routes
        .iter()
        .filter(|r| matches!(r.kind, RouteKind::Reporter | RouteKind::Recipe))
        .map(|r| format!("{}:{}", r.plugin, r.hook))
        .collect();
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    for setting in config.files.iter().flat_map(|f| f.settings.iter()) {
        if let [hooks, options, hook, ..] = setting.path.as_slice()
            && hooks == "hooks"
            && options == "options"
            && seen.insert(hook.as_str())
            && !selectable.contains(hook.as_str())
        {
            return Err(CliError::from(RuleCatalogError::HookOptionsInvalid {
                place: place_of(setting, labels),
                hook: slopvac_sanitize::line(hook),
            }));
        }
    }
    Ok(())
}

/// Refuse an extractor route whose suffix ends in a segment that a built-in text kind or binary
/// format reads, such as `.md` or `.tpl.md`, so a file name matches either a built-in reader or
/// mapped keys, never both (config.md, section 1.3.4).
///
/// # Errors
/// `config-invalid-value` for the first such route, in route order.
pub(crate) fn check_suffixes(routes: &[Route]) -> Result<(), CliError> {
    for route in routes.iter().filter(|r| r.kind == RouteKind::Extractor) {
        let Some(suffix) = &route.claim else {
            continue;
        };
        let segment = suffix.rsplit('.').next().unwrap_or_default();
        let text =
            slopvac_engine::discover::FileKind::from_file_name(&format!("x.{segment}")).is_some();
        let binary = BinaryFormat::ALL
            .iter()
            .any(|f| f.as_str().rsplit('-').next() == Some(segment));
        if text || binary {
            let refusal = HookSuffixRefusal::BuiltIn {
                place: route.place.clone(),
                suffix: slopvac_sanitize::line(suffix),
                segment: slopvac_sanitize::line(segment),
            };
            return Err(CliError::under_code(
                slopvac_config::Code::InvalidValue.as_str(),
                &refusal,
            ));
        }
    }
    Ok(())
}

/// Refuse a route of a kind that slopvac does not call yet ([`RouteKind::is_called`]), after the
/// other checks pass, so the route is never accepted and then ignored.
///
/// # Errors
/// `config-hook-unsupported` for the first such route, in route order.
pub(crate) fn check_called(routes: &[Route]) -> Result<(), CliError> {
    match routes.iter().find(|r| !r.kind.is_called()) {
        Some(route) => Err(unsupported(route)),
        None => Ok(()),
    }
}

/// The error of a route of a kind that slopvac does not call yet.
fn unsupported(route: &Route) -> CliError {
    CliError::from(RuleCatalogError::HookUnsupported {
        place: route.place.clone(),
        key: route.key.clone(),
        hook: route.label(),
        kind: route.kind.manifest_kind().to_owned(),
    })
}

/// Whether one of `hooks`, each `(kind, id, claims)`, is the hook that `route` names, with the
/// route's kind and, when the route needs one, its claim. A run and `slopvac doctor` decide a
/// route's claim with this one check.
fn claims_route<'h>(
    route: &Route,
    hooks: impl IntoIterator<Item = (&'h str, &'h str, &'h [String])>,
) -> bool {
    hooks.into_iter().any(|(kind, id, claims)| {
        id == route.hook
            && kind == route.kind.manifest_kind()
            && route
                .claim
                .as_ref()
                .is_none_or(|claim| claims.contains(claim))
    })
}

/// The claims of a hook of the protocol declaration: the list of its kind, as
/// [`slopvac_plugin_loader::HookDecl::claims`] gives it for the manifest.
fn declared_claims(hook: &slopvac_plugins::protocol::HookDecl) -> &[String] {
    match hook.kind.as_str() {
        TAGGER_KIND => &hook.tags,
        EXTRACTOR_KIND => &hook.suffixes,
        RECIPE_KIND => &hook.harnesses,
        BINARY_EXTRACTOR_KIND => &hook.formats,
        _ => &[],
    }
}

/// Refuse a scorer that `[[hooks.scorers]]` lists twice, at its second entry.
///
/// # Errors
/// `config-invalid-value` for the first repeated hook, in route order.
pub(crate) fn check_scorers(routes: &[Route]) -> Result<(), CliError> {
    let mut seen: BTreeSet<(&str, &str)> = BTreeSet::new();
    for route in routes.iter().filter(|r| r.kind == RouteKind::Scorer) {
        if !seen.insert((route.plugin.as_str(), route.hook.as_str())) {
            let refusal = HookSuffixRefusal::ScorerTwice {
                place: route.place.clone(),
                hook: route.label(),
            };
            return Err(CliError::under_code(
                slopvac_config::Code::InvalidValue.as_str(),
                &refusal,
            ));
        }
    }
    Ok(())
}

/// The declared hook of `plugins` that `route` names, when the plugin is loaded and declares a
/// hook with that id and the route's kind.
pub(crate) fn declared<'p>(
    plugins: Option<&'p Plugins>,
    route: &Route,
) -> Option<&'p slopvac_plugin_loader::HookDecl> {
    let plugin = plugins?
        .plugins()
        .iter()
        .find(|p| p.manifest().id.as_str() == route.plugin)?;
    plugin
        .manifest()
        .plugin
        .iter()
        .flat_map(|p| &p.hooks)
        .find(|h| h.id == route.hook && h.kind == route.kind.manifest_kind())
}

/// Check each route against the manifests the load read, which are the bytes the trust hash
/// covers: the plugin is loaded, declares the hook with the route's kind, and claims the route's
/// value. Nothing starts.
///
/// # Errors
/// `config-hook-unclaimed` for the first route that fails, in route order.
pub(crate) fn check_claims(routes: &[Route], plugins: Option<&Plugins>) -> Result<(), CliError> {
    for route in routes {
        let hooks = plugins
            .into_iter()
            .flat_map(Plugins::plugins)
            .filter(|p| p.manifest().id.as_str() == route.plugin)
            .flat_map(|p| p.manifest().plugin.iter().flat_map(|p| &p.hooks))
            .map(|h| (h.kind.as_str(), h.id.as_str(), h.claims()));
        if !claims_route(route, hooks) {
            return Err(unclaimed(route));
        }
    }
    Ok(())
}

/// The error of a route that no loaded plugin declares as the route needs.
fn unclaimed(route: &Route) -> CliError {
    let (kind, hook) = (route.kind.manifest_kind().to_owned(), route.label());
    let wanted = match &route.claim {
        Some(claim) => HookClaimPhrase::Claiming {
            kind,
            hook: hook.clone(),
            claim: slopvac_sanitize::line(claim),
        },
        None => HookClaimPhrase::Hook {
            kind,
            hook: hook.clone(),
        },
    };
    CliError::from(RuleCatalogError::HookUnclaimed {
        place: route.place.clone(),
        key: route.key.clone(),
        hook,
        wanted: slopvac_messages::render(&wanted),
    })
}

/// Where one routed plugin stands before any spawn, as `slopvac doctor` reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RouteStatus {
    /// Every check passes, so the plugin may start.
    Ready,
    /// No trust is recorded for its hash.
    Untrusted,
    /// The revocation list names it.
    Revoked,
    /// Its tree differs from the lock or from what trust recorded.
    HashMismatch,
    /// It is not listed, locked or installed.
    NotInstalled,
    /// Its manifest does not declare the hook as the route needs.
    Unclaimed,
    /// It declares network use and the run is offline.
    OfflineRefused,
    /// Every check passes, but slopvac does not call a hook of its kind yet, so a run stops
    /// with `config-hook-unsupported`.
    Unsupported,
    /// A check refuses it with a code that no other status names, such as `trust-env-invalid`.
    Refused(&'static str),
}

impl RouteStatus {
    /// The status of a refusal with `code`.
    pub(crate) fn of_code(code: &'static str) -> Self {
        match code {
            "plugin-untrusted" => Self::Untrusted,
            "plugin-revoked" => Self::Revoked,
            "plugin-hash-mismatch" | "plugin-tampered" => Self::HashMismatch,
            "config-hook-unclaimed" => Self::Unclaimed,
            "offline-network-needed" => Self::OfflineRefused,
            "config-hook-unsupported" => Self::Unsupported,
            "plugins-unknown-plugin" | "plugin-not-locked" | "plugin-not-installed" => {
                Self::NotInstalled
            }
            other => Self::Refused(other),
        }
    }

    /// The code of a [`Self::Refused`] status, which the report keeps beside the status.
    pub(crate) const fn code(self) -> Option<&'static str> {
        match self {
            Self::Refused(code) => Some(code),
            _ => None,
        }
    }

    /// The status name of doctor.md.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Untrusted => "untrusted",
            Self::Revoked => "revoked",
            Self::HashMismatch => "hash-mismatch",
            Self::NotInstalled => "not-installed",
            Self::Unclaimed => "unclaimed",
            Self::OfflineRefused => "offline-refused",
            Self::Unsupported => "unsupported",
            Self::Refused(_) => "refused",
        }
    }
}

/// What a run checked for a code plugin before it linted: the lock entry it read and the trust
/// hash of the launch it prepared. The plugin's host starts only when the lock still holds that
/// entry, refusing the start with `plugin-lock-changed`, and the spawn gate refuses a launch with
/// another hash with `plugin-launch-changed` (config.md, section 1.3.5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExpectedLaunch {
    /// The lock entry of the plugin, as the preflight read it.
    entry: slopvac_plugins::lock::LockedPlugin,
    /// The trust hash of the launch that the preflight prepared.
    launch: slopvac_plugins::oci::Digest,
}

impl ExpectedLaunch {
    /// The lock entry of the plugin `id` that a start read, `entry`, when it is the entry that
    /// the run's check read; else `plugin-lock-changed`, because a `plugins sync` ran in between.
    /// The comparison comes before any check of the entry's kind, so an entry that was removed
    /// or turned into a data plugin is a changed lock too, not `plugins-unknown-plugin` or
    /// `plugin-not-code`. The check read a code entry, so an equal entry is one.
    ///
    /// # Errors
    /// `plugin-lock-changed` for another entry or none.
    pub(crate) fn unchanged(
        &self,
        id: &str,
        entry: Option<slopvac_plugins::lock::LockedPlugin>,
    ) -> Result<slopvac_plugins::lock::LockedPlugin, PluginError> {
        match entry {
            Some(locked) if locked == self.entry => Ok(locked),
            _ => Err(PluginError::LockChanged(id.to_owned())),
        }
    }

    /// The trust hash of the launch that the check prepared, which the spawn gate pins.
    pub(crate) fn launch(&self) -> slopvac_plugins::oci::Digest {
        self.launch.clone()
    }
}

#[cfg(test)]
impl ExpectedLaunch {
    /// A pin for a test that never starts the plugin `id`.
    pub(crate) fn unstarted(id: &str) -> Self {
        let lock = slopvac_plugins::lock::Lockfile::parse(&format!(
            "schema_version = 3\n[[plugins]]\nid = \"{id}\"\nkind = \"code\"\nversion = \"1.0.0\"\n\
             slopvac_api = 1\nsource = \"oci://registry.example/acme/{id}:1.0.0\"\n\
             digest = \"sha256:{}\"\n",
            "1".repeat(64)
        ))
        .expect("the stub lock parses");
        Self {
            entry: lock.plugins()[0].clone(),
            launch: slopvac_plugins::oci::Digest::of(id.as_bytes()),
        }
    }
}

/// Check that the code plugin `id` may start for a run over `config`, without starting it: it
/// is locked in `lock` and installed, offline mode allows its launch, and the trust gate that a
/// spawn goes through authorizes its hash. Only a hash that `plugins trust` recorded or that
/// `SLOPVAC_TRUST` names passes. `lock` is the lock that the run's catalogue checked the
/// plugin's manifest against, so the routes approved from that manifest and the launch checked
/// here come from one entry: the project's lock is not read again. Returns that entry and the
/// launch hash it checked, which the plugin's host pins.
///
/// # Errors
/// The refusal under its own code, such as `plugins-unknown-plugin`, `plugin-not-installed`,
/// `plugin-tampered`, `offline-network-needed`, `plugin-untrusted`, `plugin-revoked` or
/// `trust-env-invalid`.
pub(crate) fn preflight(
    id: &str,
    lock: &slopvac_plugins::lock::Lockfile,
    config: Option<&LoadedConfig>,
    grants_env: bool,
    offline_flag: bool,
) -> Result<ExpectedLaunch, CliError> {
    inspect(id, Some(lock), config, grants_env, offline_flag, None)
}

/// The checks of a run for the one route `route`: the plugin is one the run loads and declares
/// the hook with the kind and claim the route needs, then the checks of [`preflight`].
///
/// Returns the lock entry and the launch hash it checked, which a start of the plugin pins.
///
/// # Errors
/// `config-hook-unclaimed`, or the refusals of [`preflight`].
pub(crate) fn check_route(
    route: &Route,
    config: Option<&LoadedConfig>,
    grants_env: bool,
    offline_flag: bool,
) -> Result<ExpectedLaunch, CliError> {
    inspect(
        &route.plugin,
        None,
        config,
        grants_env,
        offline_flag,
        Some(route),
    )
}

/// Where the route `route` of a run over `config` stands, for `slopvac doctor`, checked in the
/// order and with the checks of a run: the plugin is one the run loads and declares the hook as
/// the route needs ([`check_claims`]), then the checks of [`preflight`], then the kind is one
/// slopvac calls ([`check_called`]). Nothing is spawned.
pub(crate) fn route_status(
    route: &Route,
    config: Option<&LoadedConfig>,
    grants_env: bool,
    offline_flag: bool,
) -> RouteStatus {
    match inspect(
        &route.plugin,
        None,
        config,
        grants_env,
        offline_flag,
        Some(route),
    ) {
        Err(error) => RouteStatus::of_code(error.code),
        Ok(_) if !route.kind.is_called() => RouteStatus::Unsupported,
        Ok(_) => RouteStatus::Ready,
    }
}

/// The checks of [`preflight`], on the entry of `lock` when given, else of the project's lock,
/// read once. With `route`, the route's claim is checked first, as a run checks it: a plugin
/// that the run does not load, or whose declaration lacks the hook, fails with
/// `config-hook-unclaimed`.
fn inspect(
    id: &str,
    lock: Option<&slopvac_plugins::lock::Lockfile>,
    config: Option<&LoadedConfig>,
    grants_env: bool,
    offline_flag: bool,
    route: Option<&Route>,
) -> Result<ExpectedLaunch, CliError> {
    let root = config.map_or_else(PathBuf::new, |c| c.root.clone());
    with_run_env(|env| {
        let offline = crate::offline::project(offline_flag, env, config);
        crate::run::with_plugin_runner(true, env, &root, config, grants_env, |runner, loader| {
            inspect_with(runner, loader, id, lock, offline, route)
        })
    })
}

/// The environment that the plugin checks and starts of a run read: the process's, or under a
/// unit test the one that `crate::rule_catalog::test_seam` gives this thread, so a test can
/// run them with per-user directories and a `SLOPVAC_TRUST` of its own.
fn with_run_env<T>(f: impl FnOnce(&dyn crate::env::Env) -> T) -> T {
    #[cfg(test)]
    if let Some(env) = crate::rule_catalog::test_seam::env() {
        return f(&env);
    }
    f(&crate::env::SystemEnv)
}

/// [`inspect`] with the runner and loader built.
fn inspect_with(
    runner: &slopvac_plugins::Runner<'_>,
    loader: &crate::plugin_loader::InstalledPlugins<'_>,
    id: &str,
    lock: Option<&slopvac_plugins::lock::Lockfile>,
    offline: bool,
    route: Option<&Route>,
) -> Result<ExpectedLaunch, CliError> {
    let refused = |e: &slopvac_plugins::RunError| CliError::from_coded(e);
    if let Some(route) = route
        && !runner.loads(id).map_err(|e| refused(&e))?
    {
        return Err(unclaimed(route));
    }
    runner.require_trust_env().map_err(|e| refused(&e))?;
    let locked = match lock {
        Some(lock) => runner.locked_code_of(lock, id),
        None => runner.locked_code(id),
    }
    .map_err(|e| refused(&e))?;
    let (plugin, spec) = loader
        .try_load(&locked)
        .map_err(|e| CliError::from_coded(&e))?;
    if let Some(route) = route {
        let hooks = spec
            .declaration
            .hooks
            .iter()
            .map(|h| (h.kind.as_str(), h.id.as_str(), declared_claims(h)));
        if !claims_route(route, hooks) {
            return Err(unclaimed(route));
        }
    }
    if offline && spec.declaration.network {
        let refusal = PluginError::Offline(slopvac_sanitize::line(id));
        return Err(CliError::from_text(
            refusal.slopvac_code(),
            refusal.to_string(),
        ));
    }
    let (launch, state) = runner.trust_state(&plugin, spec).map_err(|e| refused(&e))?;
    match state {
        TrustState::Trusted | TrustState::TrustedByEnv => Ok(ExpectedLaunch {
            entry: locked,
            launch,
        }),
        TrustState::Revoked => {
            let refusal = slopvac_plugins::sync::revoked_refusal(&locked);
            Err(CliError::from_text(
                slopvac_messages::Catalog::code(&refusal),
                refusal.to_string(),
            ))
        }
        TrustState::Untrusted { .. } => {
            let target = TrustTarget::new(slopvac_sanitize::line(id));
            let refusal =
                PluginError::Untrusted(match id.parse::<slopvac_plugins::lock::PluginId>() {
                    Ok(listed) => target.with_command(listed),
                    Err(_) => target,
                });
            Err(CliError::from_text(
                refusal.slopvac_code(),
                refusal.to_string(),
            ))
        }
    }
}

/// The recipe hooks that the manifest of the plugin `id` declares, each with the harnesses it
/// claims, read from the installed tree. No trust is asked and nothing is spawned, so `setup
/// --list` and a bare harness name can read the claims of a plugin that is not trusted.
///
/// # Errors
/// The refusal of the load under its own code, such as `plugin-not-installed` or
/// `setup-harness-collision`.
pub(crate) fn declared_recipes(
    id: &str,
    config: &LoadedConfig,
) -> Result<Vec<(String, Vec<String>)>, CliError> {
    let env = crate::env::SystemEnv;
    crate::run::with_plugin_runner(
        true,
        &env,
        &config.root,
        Some(config),
        true,
        |runner, loader| {
            let refused = |e: &slopvac_plugins::RunError| CliError::from_coded(e);
            if !runner.loads(id).map_err(|e| refused(&e))? {
                return Err(CliError::from_text(
                    "plugins-unknown-plugin",
                    slopvac_sanitize::line(id),
                ));
            }
            let locked = runner.locked_code(id).map_err(|e| refused(&e))?;
            let (_, spec) = loader
                .try_load(&locked)
                .map_err(|e| CliError::from_coded(&e))?;
            Ok(spec
                .declaration
                .hooks
                .iter()
                .filter(|h| h.kind == RECIPE_KIND)
                .map(|h| (h.id.clone(), h.harnesses.clone()))
                .collect())
        },
    )
}

/// A started plugin, as the host uses it. [`Plugin`] implements it, and a test supplies its own.
pub(crate) trait Hosted: Send {
    /// Whether the plugin's `initialize` reply offers the hook.
    fn offers(&self, kind: HookKind, hook: &str) -> bool;

    /// Read one file of `format` through the binary extractor `hook`.
    ///
    /// # Errors
    /// The code of the failure, such as `plugin-timeout`.
    fn binary_extract(
        &self,
        hook: &str,
        format: BinaryFormat,
        bytes: &[u8],
    ) -> Result<Reply, &'static str>;

    /// Tag one document through the tagger `hook`, taking at most `room` tags. `None` when
    /// the reply holds more, and then no tag of it is built.
    ///
    /// # Errors
    /// The code of the failure, such as `plugin-timeout` or `plugin-output-invalid`.
    fn tag(
        &self,
        hook: &str,
        doc: Document,
        room: usize,
    ) -> Result<Option<Vec<PluginTag>>, &'static str>;

    /// Split one document into segments through the extractor `hook`.
    ///
    /// # Errors
    /// The code of the failure, such as `plugin-timeout` or `plugin-output-invalid`.
    fn extract_text(&self, hook: &str, doc: Document) -> Result<Vec<Segment>, &'static str>;

    /// Score one document through the scorer `hook`. `None` when the scorer's entry holds no
    /// score.
    ///
    /// # Errors
    /// The code of the failure.
    fn score(&self, hook: &str, doc: FindingsDocument) -> Result<Option<f64>, &'static str>;

    /// Render `report`, the schema-3 lint report, through the reporter `hook`, and return its
    /// `output`. The `media_type` of the result changes nothing.
    ///
    /// # Errors
    /// The code of the failure, such as `plugin-timeout` or `plugin-output-invalid`.
    fn render(
        &self,
        hook: &str,
        report: &serde_json::Value,
        options: &serde_json::Value,
    ) -> Result<String, &'static str>;

    /// Ask the fixer `hook` for the edits of one document.
    ///
    /// # Errors
    /// The code of the failure, such as `plugin-timeout` or `plugin-output-invalid`.
    fn fix(&self, hook: &str, doc: FindingsDocument) -> Result<Vec<FixEdit>, &'static str>;

    /// The run is over, or the plugin is no longer used. What its shutdown adds to the run's
    /// verdict: the protocol violation that ended the plugin during its shutdown, such as output
    /// past a cap that its final drain read, or output that the drain could not finish counting.
    fn shutdown(self: Box<Self>) -> Option<String>;
}

/// The one outcome of a request that held one document.
fn only<T>(
    sent: Result<Vec<slopvac_plugins::DocOutcome<T>>, PluginError>,
) -> Result<T, &'static str> {
    let mut outcomes = sent.map_err(|e| e.slopvac_code())?;
    match outcomes.pop() {
        Some(one) => one.outcome.map_err(|e| e.slopvac_code()),
        None => Err(PluginError::OutputInvalid(String::new().into()).slopvac_code()),
    }
}

impl Hosted for Plugin {
    fn offers(&self, kind: HookKind, hook: &str) -> bool {
        Self::offers(self, kind, hook)
    }

    fn binary_extract(
        &self,
        hook: &str,
        format: BinaryFormat,
        bytes: &[u8],
    ) -> Result<Reply, &'static str> {
        Self::binary_extract(self, hook, format, bytes, None).map_err(|e| e.slopvac_code())
    }

    fn tag(
        &self,
        hook: &str,
        doc: Document,
        room: usize,
    ) -> Result<Option<Vec<PluginTag>>, &'static str> {
        only(Self::tag_within(self, hook, &[doc], room))
    }

    fn extract_text(&self, hook: &str, doc: Document) -> Result<Vec<Segment>, &'static str> {
        only(Self::extract(self, hook, &[doc]))
    }

    fn score(&self, hook: &str, doc: FindingsDocument) -> Result<Option<f64>, &'static str> {
        only(Self::score(self, hook, &[doc]))
    }

    fn render(
        &self,
        hook: &str,
        report: &serde_json::Value,
        options: &serde_json::Value,
    ) -> Result<String, &'static str> {
        Self::render(self, hook, report, options)
            .map(|rendered| rendered.output)
            .map_err(|e| e.slopvac_code())
    }

    fn fix(&self, hook: &str, doc: FindingsDocument) -> Result<Vec<FixEdit>, &'static str> {
        only(Self::fix(self, hook, &[doc]))
    }

    fn shutdown(self: Box<Self>) -> Option<String> {
        let name = self.name().to_owned();
        (*self).shutdown().run_failure(&name)
    }
}

/// Starts the plugin of a host, or gives the code of the refusal.
pub(crate) type Starter = Box<dyn Fn() -> Result<Box<dyn Hosted>, &'static str> + Send + Sync>;

/// What a [`PluginHost`] holds: nothing before the first request, the started plugin, or the
/// code that every later request gets, after a failed start or a timeout.
enum State {
    Idle,
    Started(Box<dyn Hosted>),
    Failed(&'static str),
}

/// One code plugin of a run, which serves every hook the run routes to it. It starts at the
/// first request, through the same runner, trust gate and loader as `slopvac review`, and shuts
/// down when the last engine of the run drops it. One request reaches the plugin at a time.
pub(crate) struct PluginHost {
    routed: Vec<(HookKind, String)>,
    start: Starter,
    state: Mutex<State>,
}

impl PluginHost {
    /// A host for the plugin that `start` starts, which the run routes the hooks `routed` to.
    pub(crate) fn new(routed: Vec<(HookKind, String)>, start: Starter) -> Self {
        Self {
            routed,
            start,
            state: Mutex::new(State::Idle),
        }
    }

    /// A host for the code plugin `id` of a run over `config` with the `--offline` flag
    /// `offline`, pinned to `expected`, what the run's preflight checked. The `env` entries of
    /// `config` grant only with `grants_env`, when it is the run's root config. The plugin starts
    /// through the verified-copy launch of the trust gate, which hashes the tree again, so a
    /// tree that changed after the run's preflight fails with `plugin-hash-mismatch`.
    pub(crate) fn for_plugin(
        id: String,
        routed: Vec<(HookKind, String)>,
        config: Option<Arc<LoadedConfig>>,
        grants_env: bool,
        offline: bool,
        expected: ExpectedLaunch,
        budget: Arc<RunBudget>,
    ) -> Self {
        Self::new(
            routed,
            Box::new(move || {
                start_plugin(
                    &id,
                    config.as_deref(),
                    grants_env,
                    offline,
                    &expected,
                    &budget,
                )
            }),
        )
    }

    /// Run `call` on the started plugin, starting it first when no request reached it yet.
    /// A routed hook that the plugin's `initialize` reply omits gets `plugin-hook-missing`, and
    /// other hooks of the plugin go on. A timeout ends the plugin for every later request.
    fn with_started<T>(
        &self,
        kind: HookKind,
        hook: &str,
        call: impl FnOnce(&dyn Hosted) -> Result<T, &'static str>,
    ) -> Result<T, HookFailure> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if matches!(*state, State::Idle) {
            *state = match (self.start)() {
                Ok(plugin) => State::Started(plugin),
                Err(code) => State::Failed(code),
            };
        }
        let plugin = match &*state {
            State::Started(plugin) => plugin,
            State::Failed(code) => return Err(HookFailure::new(code)),
            State::Idle => return Err(HookFailure::new(crate::plugin_loader::not_loaded_code())),
        };
        let routed = self.routed.iter().any(|(k, h)| *k == kind && h == hook);
        if !routed || !plugin.offers(kind, hook) {
            return Err(HookFailure::new(hook_missing_code()));
        }
        match call(plugin.as_ref()) {
            Err(TIMEOUT) => {
                // A plugin killed by a timeout serves no further request of any kind in the run
                // (plugin-protocol.md, section 6.3), and the host does not start it again.
                if let State::Started(plugin) =
                    std::mem::replace(&mut *state, State::Failed(TIMEOUT))
                {
                    // The timeout already fails the hook, so the shutdown adds nothing.
                    drop(plugin.shutdown());
                }
                Err(HookFailure::new(TIMEOUT))
            }
            done => done.map_err(HookFailure::new),
        }
    }

    /// Read one file of `format` through the binary extractor `hook`.
    ///
    /// # Errors
    /// The host's failure, such as `plugin-timeout` or `plugin-hook-missing`.
    pub(crate) fn extract(
        &self,
        hook: &str,
        format: BinaryFormat,
        bytes: &[u8],
    ) -> Result<Reply, HookFailure> {
        self.with_started(HookKind::BinaryExtractor, hook, |plugin| {
            plugin.binary_extract(hook, format, bytes)
        })
    }

    /// Render `report` through the reporter `hook`, and return the `output` text, which is
    /// untrusted.
    ///
    /// # Errors
    /// The host's failure, such as `plugin-timeout`, `plugin-exited`, `plugin-output-invalid` or
    /// `plugin-hook-missing`.
    pub(crate) fn render(
        &self,
        hook: &str,
        report: &serde_json::Value,
        options: &serde_json::Value,
    ) -> Result<String, HookFailure> {
        self.with_started(HookKind::Reporter, hook, |plugin| {
            plugin.render(hook, report, options)
        })
    }
}

/// The reporter hook that a run's `--format plugin:<plugin>:<hook>` selected, with the host that
/// serves it and the `options` the config sends it.
#[derive(Clone)]
pub(crate) struct Reporter {
    host: Arc<PluginHost>,
    hook: String,
    label: String,
    options: serde_json::Value,
    /// The whole-run budget that the host draws on, read when the reporter finishes.
    budget: Option<Arc<RunBudget>>,
}

impl std::fmt::Debug for Reporter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reporter")
            .field("label", &self.label)
            .finish_non_exhaustive()
    }
}

impl Reporter {
    /// The reporter `hook` of `plugin`, served by `host`, with `options` as its settings.
    pub(crate) fn new(
        host: Arc<PluginHost>,
        plugin: &str,
        hook: &str,
        options: serde_json::Value,
    ) -> Self {
        Self {
            host,
            hook: hook.to_owned(),
            label: slopvac_sanitize::line(&format!("{plugin}:{hook}")),
            options,
            budget: None,
        }
    }

    /// This reporter, whose host draws on the whole-run budget `budget`.
    #[must_use]
    pub(crate) fn with_budget(mut self, budget: Arc<RunBudget>) -> Self {
        self.budget = Some(budget);
        self
    }

    /// Whether `host` serves this reporter.
    pub(crate) fn served_by(&self, host: &Arc<PluginHost>) -> bool {
        Arc::ptr_eq(&self.host, host)
    }

    /// The run delivered its report: shut the reporter's plugin down and drain its output, then
    /// the failures of the run that the shutdown found ([`finished`]).
    pub(crate) fn finish(&self) -> Vec<CliError> {
        finished(self.host.finish(), self.budget.as_deref())
    }

    /// Render `report`, the schema-3 report that `--format json` writes, and return the
    /// plugin's `output`. The text is untrusted: a caller escapes it before a terminal write.
    ///
    /// # Errors
    /// The plugin's code, such as `plugin-timeout`, `plugin-exited` or `plugin-output-invalid`,
    /// with the text of the failed reporter. Nothing was written.
    pub(crate) fn render(&self, report: &serde_json::Value) -> Result<String, CliError> {
        self.host
            .render(&self.hook, report, &self.options)
            .map_err(|failure| {
                let phrase = HookFailurePhrase::Reporter {
                    hook: self.label.clone(),
                };
                CliError::under_code(failure.code(), &phrase)
            })
    }
}

/// The `[hooks.options."<key>"]` table of `config` as a JSON object, empty when the config sets
/// none. Each setting is one leaf below the table, and a later layer's leaf replaces an earlier
/// one at the same path.
pub(crate) fn reporter_options(config: &LoadedConfig, key: &str) -> serde_json::Value {
    let mut table = serde_json::Map::new();
    for setting in config.files.iter().flat_map(|f| f.settings.iter()) {
        if let [hooks, options, hook, path @ ..] = setting.path.as_slice()
            && hooks == "hooks"
            && options == "options"
            && hook == key
        {
            insert_at(&mut table, path, &setting.value);
        }
    }
    serde_json::Value::Object(table)
}

/// Set `value` in `table` at `path`, replacing a value that is in the way of a parent.
fn insert_at(
    table: &mut serde_json::Map<String, serde_json::Value>,
    path: &[String],
    value: &serde_json::Value,
) {
    match path {
        [] => {}
        [leaf] => {
            table.insert(leaf.clone(), value.clone());
        }
        [parent, rest @ ..] => {
            let entry = table
                .entry(parent.clone())
                .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
            if !entry.is_object() {
                *entry = serde_json::Value::Object(serde_json::Map::new());
            }
            if let Some(inner) = entry.as_object_mut() {
                insert_at(inner, rest, value);
            }
        }
    }
}

/// Refuse a reporter that `--format plugin:<plugin>:<hook>` selects when `[hooks] reporters`
/// does not list it (config.md, section 1.3.4).
///
/// # Errors
/// `hook-not-allowed`, before anything is spawned.
pub(crate) fn check_selected(
    routes: &[Route],
    selected: &crate::output::PluginFormat,
) -> Result<(), CliError> {
    let listed = routes.iter().any(|r| {
        r.kind == RouteKind::Reporter && r.plugin == selected.plugin && r.hook == selected.hook
    });
    if listed {
        return Ok(());
    }
    Err(CliError::from(RuleCatalogError::HookNotAllowed {
        hook: slopvac_sanitize::line(&selected.key()),
        key: "hooks.reporters".to_owned(),
    }))
}

impl PluginHost {
    /// Tag one document through the tagger `hook`, taking at most `room` tags. `None` when
    /// the reply holds more.
    ///
    /// # Errors
    /// The host's failure, such as `plugin-timeout` or `plugin-hook-missing`.
    pub(crate) fn tag(
        &self,
        hook: &str,
        doc: Document,
        room: usize,
    ) -> Result<Option<Vec<PluginTag>>, HookFailure> {
        self.with_started(HookKind::Tagger, hook, |plugin| plugin.tag(hook, doc, room))
    }

    /// Split one document into segments through the extractor `hook`.
    ///
    /// # Errors
    /// The host's failure, such as `plugin-timeout` or `plugin-hook-missing`.
    pub(crate) fn extract_text(
        &self,
        hook: &str,
        doc: Document,
    ) -> Result<Vec<Segment>, HookFailure> {
        self.with_started(HookKind::Extractor, hook, |plugin| {
            plugin.extract_text(hook, doc)
        })
    }

    /// Score one document through the scorer `hook`.
    ///
    /// # Errors
    /// The host's failure.
    pub(crate) fn score(
        &self,
        hook: &str,
        doc: FindingsDocument,
    ) -> Result<Option<f64>, HookFailure> {
        self.with_started(HookKind::Scorer, hook, |plugin| plugin.score(hook, doc))
    }

    /// Ask the fixer `hook` for the edits of one document.
    ///
    /// # Errors
    /// The host's failure, such as `plugin-timeout` or `plugin-output-invalid`.
    pub(crate) fn fix(
        &self,
        hook: &str,
        doc: FindingsDocument,
    ) -> Result<Vec<FixEdit>, HookFailure> {
        self.with_started(HookKind::Fixer, hook, |plugin| plugin.fix(hook, doc))
    }
}

impl PluginHost {
    /// The run is over: a started plugin gets `shutdown` and `exit`, and its output is drained
    /// and counted. The protocol violation that ended it during the shutdown, if any. A later
    /// request fails as one to a plugin that shut down; the host does not start it again.
    pub(crate) fn finish(&self) -> Option<String> {
        let state = std::mem::replace(
            &mut *self.state.lock().unwrap_or_else(PoisonError::into_inner),
            State::Failed(shut_down_code()),
        );
        match state {
            State::Started(plugin) => plugin.shutdown(),
            State::Idle | State::Failed(_) => None,
        }
    }
}

/// The failures of a run that the shutdown of its plugins found: each protocol violation in
/// `violations`, such as output past a plugin's cap read by its final drain, then the breach of
/// `budget`, the whole-run budget, unless a violation already reports it. A breach found only
/// while a plugin's output drained still makes the run incomplete (threat model P3).
pub(crate) fn finished(
    violations: impl IntoIterator<Item = String>,
    budget: Option<&RunBudget>,
) -> Vec<CliError> {
    let code = PluginError::ProtocolViolation(String::new().into()).slopvac_code();
    let mut out: Vec<CliError> = violations
        .into_iter()
        .map(|v| CliError::from_text(code, slopvac_sanitize::line(&v)))
        .collect();
    if let Some(breach) = budget.and_then(RunBudget::breach) {
        let breach = slopvac_sanitize::line(&breach);
        if !out.iter().any(|e| e.message.contains(&breach)) {
            out.push(CliError::from_text(code, breach));
        }
    }
    out
}

/// The code of a request to a plugin that the run shut down.
fn shut_down_code() -> &'static str {
    PluginError::Usage(String::new()).slopvac_code()
}

impl Drop for PluginHost {
    /// A host that the run did not finish: a started plugin gets `shutdown` and `exit`. Only a
    /// run that [`PluginHost::finish`]es its hosts reads the outcome of the shutdown.
    fn drop(&mut self) {
        let state = std::mem::replace(
            self.state.get_mut().unwrap_or_else(PoisonError::into_inner),
            State::Idle,
        );
        if let State::Started(plugin) = state {
            drop(plugin.shutdown());
        }
    }
}

/// The code of a routed hook that the plugin's `initialize` reply omits, read from the catalog.
pub(crate) fn hook_missing_code() -> &'static str {
    slopvac_messages::Catalog::code(&RuleCatalogError::HookMissing {
        hook: String::new(),
    })
}

/// Start the code plugin `id`, or the code of the refusal. The runner starts offline, so it
/// fetches nothing. In offline mode a plugin that declares network use does not start.
fn start_plugin(
    id: &str,
    config: Option<&LoadedConfig>,
    grants_env: bool,
    offline_flag: bool,
    expected: &ExpectedLaunch,
    budget: &Arc<RunBudget>,
) -> Result<Box<dyn Hosted>, &'static str> {
    let root = config.map_or_else(PathBuf::new, |c| c.root.clone());
    with_run_env(|env| {
        let offline = crate::offline::project(offline_flag, env, config);
        crate::run::with_plugin_runner(true, env, &root, config, grants_env, |runner, loader| {
            let started = runner
                .lock_entry(id)
                .map_err(|e| e.code())
                .and_then(|entry| expected.unchanged(id, entry).map_err(|e| e.slopvac_code()))
                .and_then(|locked| {
                    runner
                        .require_trust_env()
                        .map(|()| locked)
                        .map_err(|e| e.code())
                })
                .and_then(|locked| loader.try_load(&locked).map_err(|e| e.code()))
                .and_then(|(plugin, spec)| {
                    runner
                        .start_pinned(
                            &plugin,
                            spec,
                            &HostConfig {
                                budget: Arc::clone(budget),
                                ..host_config(offline)
                            },
                            expected.launch(),
                        )
                        .map_err(|e| e.code())
                });
            Ok(started.map(|plugin| Box::new(plugin) as Box<dyn Hosted>))
        })
        .unwrap_or_else(|e: CliError| Err(e.code))
    })
}

/// The host settings for a plugin of a lint run: its standard error reaches the debug log by
/// length only, because the plugin receives whole documents and can echo them (threat model
/// C1). `offline` is the run's resolved offline mode.
pub(crate) fn host_config(offline: bool) -> HostConfig {
    #[allow(
        unused_mut,
        reason = "only the test-hook-timeout feature changes the timers"
    )]
    let mut config = HostConfig {
        stderr_log: StderrLog::Lengths,
        offline,
        ..HostConfig::default()
    };
    #[cfg(feature = "test-hook-timeout")]
    {
        config.timeouts.hook = std::time::Duration::from_millis(300);
    }
    config
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use slopvac_extract::Failure;

    use super::*;

    /// A project at `dir` whose config lists the code plugin `acme` and whose lock records
    /// `acme` at `version`.
    fn locked_project(dir: &std::path::Path, version: &str) -> Arc<LoadedConfig> {
        project_locking(dir, "acme", "code", version)
    }

    /// A project at `dir` whose config lists the code plugin `acme` and whose lock records the
    /// plugin `id` of kind `kind` at `version`.
    fn project_locking(
        dir: &std::path::Path,
        id: &str,
        kind: &str,
        version: &str,
    ) -> Arc<LoadedConfig> {
        std::fs::create_dir_all(dir.join(".slopvac")).unwrap();
        std::fs::write(
            dir.join(".slopvac/plugins.lock"),
            format!(
                "schema_version = 3\n[[plugins]]\nid = \"{id}\"\nkind = \"{kind}\"\n\
                 version = \"{version}\"\nslopvac_api = 1\n\
                 source = \"oci://registry.example/acme/{id}:1.0.0\"\n\
                 digest = \"sha256:{}\"\n",
                "1".repeat(64)
            ),
        )
        .unwrap();
        let text = "schema_version = 3\n[[plugins]]\nid = \"acme\"\n\
                    source = \"oci://registry.example/acme/acme:1.0.0\"\n\
                    [hooks]\nreporters = [\"acme:html\"]\n";
        Arc::new(
            slopvac_config::load_text(
                &dir.join("slopvac.toml"),
                "slopvac.toml",
                text.to_owned(),
                crate::lint_settings::presets(),
            )
            .expect("the config loads"),
        )
    }

    /// A `plugins sync` between the preflight and the first hook call changes the lock entry:
    /// the host refuses the start with `plugin-lock-changed`, and a later call fails the same
    /// way without a second start.
    #[test]
    fn a_lock_entry_changed_after_the_preflight_refuses_the_start() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let config = locked_project(&root, "2.0.0");
        let host = PluginHost::for_plugin(
            "acme".to_owned(),
            vec![(HookKind::Reporter, "html".to_owned())],
            Some(config),
            true,
            true,
            ExpectedLaunch::unstarted("acme"),
            Arc::default(),
        );
        let options = serde_json::json!({});

        let first = host.render("html", &serde_json::json!({}), &options);
        let second = host.render("html", &serde_json::json!({}), &options);

        assert_eq!(
            first.err().map(HookFailure::code),
            Some("plugin-lock-changed")
        );
        assert_eq!(
            second.err().map(HookFailure::code),
            Some("plugin-lock-changed")
        );
    }

    /// A valid lock written between the preflight and the start that no longer holds the code
    /// entry the preflight checked, because the entry went or turned into a data plugin, is a
    /// changed lock: the comparison comes before the kind is classified.
    #[rstest::rstest]
    #[case::entry_removed("other", "code")]
    #[case::entry_turned_data("acme", "data")]
    fn a_lock_entry_removed_or_turned_data_after_the_preflight_is_a_changed_lock(
        #[case] id: &str,
        #[case] kind: &str,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let config = project_locking(&root, id, kind, "1.0.0");
        let host = PluginHost::for_plugin(
            "acme".to_owned(),
            vec![(HookKind::Reporter, "html".to_owned())],
            Some(config),
            true,
            true,
            ExpectedLaunch::unstarted("acme"),
            Arc::default(),
        );

        let code = host
            .render("html", &serde_json::json!({}), &serde_json::json!({}))
            .err()
            .map(HookFailure::code);

        assert_eq!(code, Some("plugin-lock-changed"));
    }

    /// The control: the same lock entry passes the comparison, and the start goes on to the
    /// install check, which finds no installed tree, so the refusal above comes from the
    /// comparison alone.
    #[test]
    fn the_lock_entry_the_preflight_read_passes_the_start_check() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let config = locked_project(&root, "1.0.0");
        let host = PluginHost::for_plugin(
            "acme".to_owned(),
            vec![(HookKind::Reporter, "html".to_owned())],
            Some(config),
            true,
            true,
            ExpectedLaunch::unstarted("acme"),
            Arc::default(),
        );
        let (data, state) = (root.join("home/data"), root.join("home/state"));
        let env = crate::env::MapEnv::new(
            &[
                ("XDG_DATA_HOME", data.to_str().unwrap()),
                ("XDG_STATE_HOME", state.to_str().unwrap()),
            ],
            false,
        );

        let code = crate::rule_catalog::test_seam::with(env, None, || {
            host.render("html", &serde_json::json!({}), &serde_json::json!({}))
                .err()
                .map(HookFailure::code)
        });

        assert_eq!(code, Some("plugin-not-installed"));
    }

    /// A started plugin that offers `offered` and answers each extract with the next code of
    /// `answers`, or a reply once they run out.
    struct Fake {
        offered: Vec<String>,
        answers: Mutex<Vec<&'static str>>,
    }

    impl Hosted for Fake {
        fn offers(&self, kind: HookKind, hook: &str) -> bool {
            let _ = kind;
            self.offered.iter().any(|h| h == hook)
        }

        fn binary_extract(
            &self,
            _hook: &str,
            _format: BinaryFormat,
            _bytes: &[u8],
        ) -> Result<Reply, &'static str> {
            match self.answers.lock().unwrap().pop() {
                Some(code) => Err(code),
                None => Ok(Reply::Failed(Failure::Malformed)),
            }
        }

        fn tag(
            &self,
            _hook: &str,
            _doc: Document,
            _room: usize,
        ) -> Result<Option<Vec<PluginTag>>, &'static str> {
            Err("plugin-hook-missing")
        }

        fn extract_text(&self, _hook: &str, _doc: Document) -> Result<Vec<Segment>, &'static str> {
            Err("plugin-hook-missing")
        }

        fn score(&self, _hook: &str, _doc: FindingsDocument) -> Result<Option<f64>, &'static str> {
            Err("plugin-hook-missing")
        }

        fn render(
            &self,
            _hook: &str,
            report: &serde_json::Value,
            options: &serde_json::Value,
        ) -> Result<String, &'static str> {
            match self.answers.lock().unwrap().pop() {
                Some(code) => Err(code),
                None => Ok(format!("{report}|{options}")),
            }
        }

        fn fix(&self, _hook: &str, _doc: FindingsDocument) -> Result<Vec<FixEdit>, &'static str> {
            Err("plugin-hook-missing")
        }

        fn shutdown(self: Box<Self>) -> Option<String> {
            None
        }
    }

    /// A host over [`Fake`] with `answers`, routed `routed` and offering `offered`, and the
    /// count of its starts.
    fn host(
        routed: &[&str],
        offered: &[&str],
        answers: &[&'static str],
    ) -> (PluginHost, Arc<AtomicUsize>) {
        let starts = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&starts);
        let offered: Vec<String> = offered.iter().map(|s| (*s).to_owned()).collect();
        let answers: Vec<&'static str> = answers.iter().rev().copied().collect();
        let host = PluginHost::new(
            routed
                .iter()
                .map(|h| (HookKind::BinaryExtractor, (*h).to_owned()))
                .collect(),
            Box::new(move || {
                counted.fetch_add(1, Ordering::SeqCst);
                Ok(Box::new(Fake {
                    offered: offered.clone(),
                    answers: Mutex::new(answers.clone()),
                }) as Box<dyn Hosted>)
            }),
        );
        (host, starts)
    }

    fn code(result: Result<Reply, HookFailure>) -> Option<&'static str> {
        result.err().map(HookFailure::code)
    }

    #[test]
    fn one_host_starts_its_plugin_once_for_every_routed_hook() {
        let (host, starts) = host(&["a", "b"], &["a", "b"], &[]);

        assert_eq!(code(host.extract("a", BinaryFormat::Docx, b"x")), None);
        assert_eq!(code(host.extract("b", BinaryFormat::Docx, b"x")), None);

        assert_eq!(starts.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_timeout_fails_every_later_request_of_the_plugin_with_no_restart() {
        let (host, starts) = host(&["a", "b"], &["a", "b"], &[TIMEOUT]);

        let first = code(host.extract("a", BinaryFormat::Docx, b"x"));
        let later_same = code(host.extract("a", BinaryFormat::Docx, b"x"));
        let later_other = code(host.extract("b", BinaryFormat::Docx, b"x"));

        assert_eq!(
            (first, later_same, later_other),
            (Some(TIMEOUT), Some(TIMEOUT), Some(TIMEOUT))
        );
        assert_eq!(starts.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_routed_hook_the_reply_omits_fails_alone_and_the_others_go_on() {
        let (host, starts) = host(&["a", "b"], &["a"], &[]);

        let missing = code(host.extract("b", BinaryFormat::Docx, b"x"));
        let offered = code(host.extract("a", BinaryFormat::Docx, b"x"));

        assert_eq!((missing, offered), (Some(hook_missing_code()), None));
        assert_eq!(hook_missing_code(), "plugin-hook-missing");
        assert_eq!(starts.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn another_failure_keeps_the_plugin_for_the_next_request() {
        let (host, starts) = host(&["a"], &["a"], &["plugin-output-invalid"]);

        let first = code(host.extract("a", BinaryFormat::Docx, b"x"));
        let second = code(host.extract("a", BinaryFormat::Docx, b"x"));

        assert_eq!((first, second), (Some("plugin-output-invalid"), None));
        assert_eq!(starts.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_failed_start_gives_its_code_to_every_request_and_is_not_retried() {
        let starts = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&starts);
        let host = PluginHost::new(
            vec![(HookKind::BinaryExtractor, "a".to_owned())],
            Box::new(move || {
                counted.fetch_add(1, Ordering::SeqCst);
                Err("plugin-spawn-failed")
            }),
        );

        let codes = [
            code(host.extract("a", BinaryFormat::Docx, b"x")),
            code(host.extract("a", BinaryFormat::Docx, b"x")),
        ];

        assert_eq!(codes, [Some("plugin-spawn-failed"); 2]);
        assert_eq!(starts.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_reporter_gets_the_report_and_options_and_returns_the_output() {
        let host = Arc::new(reporter_host(&["html"], &[]));
        let reporter = Reporter::new(host, "acme", "html", serde_json::json!({"a": 1}));

        let output = reporter.render(&serde_json::json!({"r": true}));

        assert_eq!(output.unwrap(), "{\"r\":true}|{\"a\":1}");
    }

    #[test]
    fn a_failed_render_keeps_the_plugin_code_and_names_the_reporter() {
        let host = Arc::new(reporter_host(&["html"], &["plugin-exited"]));
        let reporter = Reporter::new(host, "acme", "html", serde_json::json!({}));

        let error = reporter.render(&serde_json::json!({})).unwrap_err();

        assert_eq!(error.code, "plugin-exited");
        assert!(error.message.contains("acme:html"), "{}", error.message);
    }

    #[test]
    fn a_reporter_the_reply_omits_is_hook_missing() {
        let host = Arc::new(reporter_host(&["other"], &[]));
        let reporter = Reporter::new(host, "acme", "html", serde_json::json!({}));

        let error = reporter.render(&serde_json::json!({})).unwrap_err();

        assert_eq!(error.code, "plugin-hook-missing");
    }

    #[test]
    fn a_timed_out_render_ends_the_plugin_for_every_later_request() {
        let host = Arc::new(reporter_host(&["html"], &[TIMEOUT]));
        let reporter = Reporter::new(host, "acme", "html", serde_json::json!({}));

        let first = reporter.render(&serde_json::json!({})).unwrap_err().code;
        let second = reporter.render(&serde_json::json!({})).unwrap_err().code;

        assert_eq!((first, second), (TIMEOUT, TIMEOUT));
    }

    /// A host routed to the reporter `html`, whose plugin offers `offered` and answers each
    /// request with the next code of `answers`, or a reply once they run out.
    fn reporter_host(offered: &[&str], answers: &[&'static str]) -> PluginHost {
        let offered: Vec<String> = offered.iter().map(|s| (*s).to_owned()).collect();
        let answers: Vec<&'static str> = answers.iter().rev().copied().collect();
        PluginHost::new(
            vec![(HookKind::Reporter, "html".to_owned())],
            Box::new(move || {
                Ok(Box::new(Fake {
                    offered: offered.clone(),
                    answers: Mutex::new(answers.clone()),
                }) as Box<dyn Hosted>)
            }),
        )
    }

    fn route(kind: RouteKind, hook: &str) -> Route {
        Route {
            kind,
            plugin: "acme".to_owned(),
            hook: hook.to_owned(),
            claim: None,
            min: None,
            key: "hooks.reporters".to_owned(),
            place: String::new(),
            rules: Vec::new(),
        }
    }

    #[rstest::rstest]
    #[case::listed(RouteKind::Reporter, "html", None)]
    #[case::other_hook(RouteKind::Reporter, "other", Some("hook-not-allowed"))]
    #[case::other_kind(RouteKind::Tagger, "html", Some("hook-not-allowed"))]
    fn a_selected_reporter_must_be_listed(
        #[case] kind: RouteKind,
        #[case] hook: &str,
        #[case] code: Option<&str>,
    ) {
        let selected = crate::output::PluginFormat::parse("plugin:acme:html").unwrap();

        let result = check_selected(&[route(kind, hook)], &selected);

        assert_eq!(result.err().map(|e| e.code), code);
    }

    #[test]
    fn an_empty_route_table_allows_no_reporter() {
        let selected = crate::output::PluginFormat::parse("plugin:acme:html").unwrap();

        assert_eq!(
            check_selected(&[], &selected).err().map(|e| e.code),
            Some("hook-not-allowed")
        );
    }

    /// A config of `text`, as the loader reads a `slopvac.toml` in `dir`.
    fn config_of(dir: &std::path::Path, text: &str) -> LoadedConfig {
        slopvac_config::load_text(
            &dir.join("slopvac.toml"),
            "slopvac.toml",
            text.to_owned(),
            crate::lint_settings::presets(),
        )
        .expect("the config loads")
    }

    #[test]
    fn the_options_table_becomes_one_object_and_no_table_gives_an_empty_one() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = config_of(
            dir.path(),
            "schema_version = 3\n[hooks]\nreporters = [\"acme:html\"]\n\
             [hooks.options.\"acme:html\"]\ntitle = \"Weekly\"\ntags = [\"a\", \"b\"]\n\
             [hooks.options.\"acme:html\".theme]\ndark = true\n",
        );

        let options = reporter_options(&config, "acme:html");
        let none = reporter_options(&config, "acme:other");

        assert_eq!(
            options.to_string(),
            r#"{"tags":["a","b"],"theme":{"dark":true},"title":"Weekly"}"#
        );
        assert_eq!(none.to_string(), "{}");
    }

    #[rstest::rstest]
    #[case::listed("reporters = [\"acme:html\"]", None)]
    #[case::other_reporter("reporters = [\"acme:other\"]", Some("config-hook-options-invalid"))]
    #[case::listed_as_tagger("taggers = [\"acme:html\"]", Some("config-hook-options-invalid"))]
    fn an_options_table_needs_a_listed_reporter_or_recipe(
        #[case] list: &str,
        #[case] code: Option<&str>,
    ) {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = config_of(
            dir.path(),
            &format!(
                "schema_version = 3\n[hooks]\n{list}\n[hooks.options.\"acme:html\"]\ntitle = \"x\"\n"
            ),
        );
        let routes = hook_routes(&config, &FileLabels::default());

        let result = check_options(&config, &routes, &FileLabels::default());

        assert_eq!(result.err().map(|e| e.code), code);
    }

    #[test]
    fn a_reporter_route_needs_a_reporter_hook_of_that_id() {
        let route = route(RouteKind::Reporter, "html");
        let none: &[String] = &[];

        assert!(claims_route(&route, [("reporter", "html", none)]));
        assert!(!claims_route(&route, [("tagger", "html", none)]));
        assert!(!claims_route(&route, [("reporter", "other", none)]));
    }
}
