//! `slopvac doctor`: a read-only report on the binary, its configuration and its local state.
//!
//! The JSON shape is `schemas/v3/doctor-report.schema.json`; docs/contract/doctor.md specifies
//! it. Doctor opens no connection and changes no file. The update facts and the directories come
//! through the traits below, and [`config`] lists the files of the resolved configuration.

pub mod config;
pub mod dirs;
pub mod load;
mod messages;
pub mod read;
pub mod reviewers;
pub mod revocation;
mod schema;
pub mod update;

use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::Serialize;
use slopvac_messages::Catalog as _;
use slopvac_model::x_extensions;
use slopvac_plugins::lock::{LockError, Lockfile, PluginKind};
use slopvac_plugins::oci::valid_registry;
use slopvac_plugins::sign::{PinScope, PublicKey};
use slopvac_plugins::sync::{PluginState, Store, status};
use slopvac_plugins::trust::{MAX_STORE_FILE_BYTES, parse_store};

use crate::env::Env;
use crate::redact::path_for_log as redacted_path;
use messages::Doctor;
pub use messages::message_entries;
use read::{ReadProblem, read_bounded};

/// A path safe to print (policies.md, section 1.7), with `/` as the separator on every
/// platform, so the report reads the same everywhere.
fn path_for_log(path: &Path, cwd: &Path) -> String {
    let shown = redacted_path(path, cwd);
    if cfg!(windows) {
        shown.replace('\\', "/")
    } else {
        shown
    }
}

/// Largest lockfile doctor reads, as the lock reader's own cap.
const MAX_LOCK_BYTES: u64 = slopvac_plugins::lock::MAX_LOCK_BYTES as u64;
/// Most entries the directory size walk visits. The schema and the spec say 10000.
pub const WALK_LIMIT: usize = 10_000;

/// What the update cache and the install say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateFacts {
    /// Stable id of the install method.
    pub install_method: &'static str,
    /// The command that upgrades this install.
    pub upgrade_command: Option<String>,
    /// Why update checks are off, if they are.
    pub disabled_by: Option<&'static str>,
    /// The cached latest release and the unix time it was checked.
    pub cached_latest: Option<(String, u64)>,
}

/// Source of [`UpdateFacts`].
pub trait UpdateProbe {
    /// Read the facts. Reads local files only.
    fn facts(
        &self,
        env: &dyn Env,
        offline: bool,
        config_update_check: Option<bool>,
        cache_dir: Option<&Path>,
    ) -> UpdateFacts;
}

/// One status of a config source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
#[schemars(inline, transform = schema::extensible)]
pub enum SourceStatus {
    /// Reads, parses and passes validation.
    Ok,
    /// A 2.x file.
    Legacy,
    /// The file does not exist.
    Missing,
    /// The file could not be read.
    Unreadable,
    /// The file is not valid.
    Invalid,
}

/// A config file that was found, before path redaction.
#[derive(Debug, Clone)]
pub struct RawSource {
    /// `explicit`, `project` or `extends`.
    pub layer: &'static str,
    /// Where the file is.
    pub path: PathBuf,
    /// What reading it showed.
    pub status: SourceStatus,
    /// A message with no path, when the status is not ok.
    pub error: Option<String>,
    /// The code a run reports for the failure, when the status is not ok.
    pub code: Option<&'static str>,
}

/// What resolving the configuration found.
#[derive(Debug, Clone, Default)]
pub struct ConfigScan {
    /// Sources in the order the resolution read them, up to a failure.
    pub sources: Vec<RawSource>,
    /// The resolved `[network] offline` is on.
    pub offline: bool,
    /// The resolved `[network] update_check`.
    pub update_check: Option<bool>,
    /// The configuration does not resolve, so no update check starts.
    pub unresolved: bool,
}

/// A per-user directory and how it was chosen.
#[derive(Debug, Clone)]
pub struct Located {
    /// The directory, or `None` when the environment gives no home.
    pub path: Option<PathBuf>,
    /// An environment variable name, `default` or `unresolved`.
    pub source: String,
    /// How to print the directory when it is outside the working directory: its location
    /// spelled from its source, such as `~/.cache/slopvac` or `$XDG_STATE_HOME/slopvac`, which
    /// holds no absolute path. `None` prints `<external>/<name>`.
    pub shown: Option<String>,
}

impl Located {
    /// A resolved directory.
    #[must_use]
    pub fn at(path: PathBuf, source: &str) -> Self {
        Self {
            path: Some(path),
            source: source.to_owned(),
            shown: None,
        }
    }

    /// This directory, printed as `shown` when it is outside the working directory.
    #[must_use]
    pub fn shown_as(mut self, shown: String) -> Self {
        self.shown = Some(shown);
        self
    }

    /// No directory could be derived.
    #[must_use]
    pub fn unresolved() -> Self {
        Self {
            path: None,
            source: "unresolved".to_owned(),
            shown: None,
        }
    }
}

/// Source of the per-user directories.
pub trait Dirs {
    /// The cache directory.
    fn cache(&self, env: &dyn Env) -> Located;
    /// The data directory, which is the plugin store root.
    fn data(&self, env: &dyn Env) -> Located;
    /// The state directory, which holds the trust store.
    fn state(&self, env: &dyn Env) -> Located;
}

/// Everything a report needs from outside.
pub struct Inputs<'a> {
    /// Environment access.
    pub env: &'a dyn Env,
    /// Working directory. Printed paths are relative to it.
    pub cwd: &'a Path,
    /// `--offline` was given.
    pub offline_flag: bool,
    /// The running version.
    pub version: &'a str,
    /// Update facts.
    pub update: &'a dyn UpdateProbe,
    /// The configuration sources, from the command preflight.
    pub config: &'a ConfigScan,
    /// Per-user directories.
    pub dirs: &'a dyn Dirs,
    /// Most entries the size walk of a directory visits. Use [`WALK_LIMIT`].
    pub walk_limit: usize,
    /// Loads each locked plugin that is installed and intact. Use [`load::RunLoad`].
    pub plugin_load: &'a dyn load::PluginLoad,
    /// The routes of the project config, each with its status, checked without a spawn.
    pub routes: &'a dyn RouteProbe,
    /// The reviewer agent files of the project. Use [`reviewers::InstalledReviewers`].
    pub reviewers: &'a dyn ReviewerProbe,
    /// The revocation list cache. Use [`revocation::CachedRevocations`].
    pub revocation: &'a dyn RevocationProbe,
}

/// One route of a project's config and where it stands, as a [`RouteProbe`] gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteLine {
    /// The manifest kind of the hook.
    pub kind: &'static str,
    /// The hook as `<plugin>:<hook>`.
    pub hook: String,
    /// A route status name of doctor.md, section 2.4.
    pub status: &'static str,
    /// The stable code of the refusal when the status is `refused`, otherwise `None`.
    pub code: Option<&'static str>,
}

/// The routes of a project's config and where each stands, for the report's `routes`.
pub trait RouteProbe {
    /// Each route, in route order.
    fn routes(&self) -> Vec<RouteLine>;
}

/// One reviewer agent file of the project, as a [`ReviewerProbe`] gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewerLine {
    /// The harness name.
    pub harness: &'static str,
    /// The file, relative to the project root.
    pub path: PathBuf,
    /// The model the file sets, or `None` when the harness picks one.
    pub model: Option<String>,
}

/// A managed reviewer agent path that holds something the probe could not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreadableReviewer {
    /// The harness name.
    pub harness: &'static str,
    /// The path, relative to the project root.
    pub path: PathBuf,
}

/// The reviewer agent files of a project, as a [`ReviewerProbe`] gives them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reviewers {
    /// Each managed reviewer agent file, in harness order.
    pub lines: Vec<ReviewerLine>,
    /// Each managed reviewer agent path that could not be read, in harness order.
    pub unreadable: Vec<UnreadableReviewer>,
}

/// The reviewer agent files that `slopvac setup` manages in a project.
pub trait ReviewerProbe {
    /// The managed reviewer agent files under `project_root`, and the paths that could not be
    /// read.
    fn reviewers(&self, project_root: &Path) -> Reviewers;
}

/// A project with no reviewer agent.
#[derive(Debug, Default)]
pub struct NoReviewers;

impl ReviewerProbe for NoReviewers {
    fn reviewers(&self, _: &Path) -> Reviewers {
        Reviewers::default()
    }
}

/// What the revocation list cache holds, as a [`RevocationProbe`] gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevocationFacts {
    /// `ok`, `expired`, `absent` or `invalid`.
    pub status: &'static str,
    /// The signed `issued` time of the list.
    pub issued: Option<String>,
    /// The signed `expires` time of the list.
    pub expires: Option<String>,
    /// The unsigned time the list was fetched.
    pub fetched_at: Option<String>,
    /// Whole days from now to `expires`, negative once it has passed.
    pub days_left: Option<i64>,
}

impl RevocationFacts {
    /// No list was ever fetched, or there is no state directory.
    #[must_use]
    pub const fn absent() -> Self {
        Self {
            status: "absent",
            issued: None,
            expires: None,
            fetched_at: None,
            days_left: None,
        }
    }

    /// A cache that does not hold a list the compiled root signed.
    #[must_use]
    pub const fn invalid() -> Self {
        Self {
            status: "invalid",
            issued: None,
            expires: None,
            fetched_at: None,
            days_left: None,
        }
    }
}

/// The revocation list cache of the per-user state directory, read without a fetch.
pub trait RevocationProbe {
    /// The cache under `state_dir`, or `None` when this probe reports no revocation section.
    fn facts(&self, state_dir: Option<&Path>) -> Option<RevocationFacts>;
}

/// A report with no revocation section.
#[derive(Debug, Default)]
pub struct NoRevocations;

impl RevocationProbe for NoRevocations {
    fn facts(&self, _: Option<&Path>) -> Option<RevocationFacts> {
        None
    }
}

/// Fewer whole days than this to the signed `expires` of the cached list is a warning.
pub const REVOCATIONS_WARN_DAYS: i64 = 7;

/// A project with no route.
#[derive(Debug, Default)]
pub struct NoRoutes;

impl RouteProbe for NoRoutes {
    fn routes(&self) -> Vec<RouteLine> {
        Vec::new()
    }
}

/// The only `schema_version` of the doctor report.
pub const SCHEMA_VERSION: u8 = 3;

/// The report. Field order is the JSON key order.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(transform = x_extensions)]
pub struct Report {
    // The shared definition, not the Rust integer range.
    #[schemars(schema_with = "schema::schema_version")]
    schema_version: u8,
    /// True when nothing needs attention: configuration is valid, the lockfile parses, no plugin
    /// is tampered, every installed plugin loads or only awaits `plugins trust`, every route needs no
    /// repair, the trust store is readable and the revocation list cache is not `invalid`. The exit code is 0 when true and 2 when false. An available update, a
    /// missing lockfile, an empty trust store, a plugin that awaits trust or a warning do not
    /// make it false.
    pub ok: bool,
    slopvac: Binary,
    platform: Platform,
    update: Update,
    offline: Offline,
    config: Config,
    plugins: Plugins,
    /// One entry per hook that `[formats]` or `[hooks]` routes to a plugin, in config order.
    /// Doctor checks each route as a run does before it lints, and starts no plugin. Absent
    /// when the config routes no hook.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[schemars(default)]
    routes: Vec<RouteEntry>,
    /// One entry per reviewer agent file that `slopvac setup` manages, in harness order. Absent
    /// when the project has none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[schemars(default)]
    reviewers: Vec<ReviewerEntry>,
    trust: Trust,
    /// The cached revocation list, read without a fetch.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "RevocationSection")]
    revocations: Option<RevocationSection>,
    directories: Directories,
    /// Facts worth acting on that do not make `ok` false, such as a reviewer agent that sets no
    /// model. Absent when there is none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[schemars(default)]
    warnings: Vec<Warning>,
}

/// The revocation list cache (doctor.md, section 2.8).
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(transform = x_extensions)]
struct RevocationSection {
    /// `ok`: a list the compiled release root signed, up to and including its `expires`.
    /// `expired`: such a list after its `expires`, which a run uses with a notice. `absent`: no
    /// list was ever fetched. `invalid`: the cache cannot be opened or read, is over 3 MiB, is
    /// not in the cache format (an invalid unsigned `fetched_at` included), does not hold a list
    /// the root signed or is not a regular file. Doctor refuses a symlink even where a run
    /// follows it to a valid list.
    #[schemars(schema_with = "schema::revocations_status")]
    status: &'static str,
    #[schemars(schema_with = "schema::nullable_message")]
    error: Option<String>,
    /// The signed `issued` time, or null without a list.
    #[schemars(schema_with = "schema::nullable_utc_time")]
    issued: Option<String>,
    /// The signed `expires` time, or null without a list.
    #[schemars(schema_with = "schema::nullable_utc_time")]
    expires: Option<String>,
    /// When the list was fetched. Unsigned and for display only. Null without a list.
    #[schemars(schema_with = "schema::nullable_utc_time")]
    fetched_at: Option<String>,
    /// Whole days from the run to `expires`, negative once it has passed. Null without a list.
    days_left: Option<i64>,
}

/// The revocation section and its warnings.
fn revocations_report(facts: RevocationFacts) -> (RevocationSection, Vec<Warning>) {
    let mut warnings = Vec::new();
    match facts.status {
        "absent" => {
            let notice = slopvac_plugins::revoke::RevocationNotice::Missing;
            warnings.push(Warning {
                code: notice.code(),
                message: notice.to_string(),
            });
        }
        "expired" => {
            let notice = slopvac_plugins::revoke::RevocationNotice::Stale {
                issued: facts.issued.clone().unwrap_or_default(),
                expires: facts.expires.clone().unwrap_or_default(),
            };
            warnings.push(Warning {
                code: notice.code(),
                message: notice.to_string(),
            });
        }
        _ => {}
    }
    if let Some(days) = facts
        .days_left
        .filter(|d| (0..REVOCATIONS_WARN_DAYS).contains(d))
        && facts.status == "ok"
    {
        warnings.push(Warning::of(&Doctor::RevocationsExpiring {
            days: days.unsigned_abs(),
        }));
    }
    let section = RevocationSection {
        status: facts.status,
        error: (facts.status == "invalid").then(|| Doctor::RevocationsInvalid.to_string()),
        issued: facts.issued,
        expires: facts.expires,
        fetched_at: facts.fetched_at,
        days_left: facts.days_left,
    };
    (section, warnings)
}

/// A reviewer agent file and the model it sets.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(transform = x_extensions)]
struct ReviewerEntry {
    /// The harness the file is for, such as `claude` or `pi`.
    #[schemars(length(min = 1))]
    harness: &'static str,
    #[schemars(with = "schema::PathText")]
    file: String,
    /// Whether the file sets a model. False when the `model:` line is absent, commented out or
    /// `inherit`, so the harness picks the model.
    model_set: bool,
    /// The model the file sets, or null when it sets none or the value is not a printable model
    /// name.
    #[schemars(schema_with = "schema::nullable_model")]
    model: Option<String>,
}

/// A fact worth acting on that does not make `ok` false.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(transform = x_extensions)]
struct Warning {
    /// The stable warning code, such as `doctor-reviewer-model-unset`.
    #[schemars(schema_with = "schema::code")]
    code: &'static str,
    #[schemars(with = "schema::MessageText")]
    message: String,
}

impl Warning {
    fn of(message: &Doctor) -> Self {
        Self {
            code: message.code(),
            message: message.to_string(),
        }
    }
}

/// Whether a model name from a reviewer file may be printed: a short name of letters, digits
/// and the punctuation of model ids, so a hand-edited file cannot put other text in the report.
fn printable_model(model: &str) -> bool {
    model.len() <= 128
        && model
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && model
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._:/@+#-".contains(c))
}

/// The reviewer entries of the project, a warning for each one that sets no model and a warning
/// for each managed path that could not be read.
fn reviewers_report(
    probe: &dyn ReviewerProbe,
    project_root: &Path,
    cwd: &Path,
) -> (Vec<ReviewerEntry>, Vec<Warning>) {
    let mut warnings = Vec::new();
    let found = probe.reviewers(project_root);
    let entries = found
        .lines
        .into_iter()
        .map(|line| {
            let file = path_for_log(&project_root.join(&line.path), cwd);
            if line.model.is_none() {
                warnings.push(Warning::of(&Doctor::ReviewerModelUnset {
                    harness: line.harness.to_owned(),
                    path: slopvac_sanitize::line(&file),
                }));
            }
            ReviewerEntry {
                harness: line.harness,
                model_set: line.model.is_some(),
                model: line.model.filter(|m| printable_model(m)),
                file,
            }
        })
        .collect();
    for unreadable in found.unreadable {
        let file = path_for_log(&project_root.join(&unreadable.path), cwd);
        warnings.push(Warning::of(&Doctor::ReviewerUnreadable {
            harness: unreadable.harness.to_owned(),
            path: slopvac_sanitize::line(&file),
        }));
    }
    (entries, warnings)
}

/// One route of the project config and where it stands before any spawn.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(transform = x_extensions)]
struct RouteEntry {
    /// The manifest kind of the hook, such as `tagger` or `binary-extractor`.
    #[schemars(length(min = 1))]
    kind: &'static str,
    /// The hook as `<plugin>:<hook>`.
    #[schemars(length(min = 1))]
    hook: String,
    /// `ready` when the plugin may start. `untrusted`, `revoked` or `hash-mismatch` for a trust
    /// hash that is not authorized, `not-installed` for a plugin that is not locked or
    /// installed, `unclaimed` for a plugin that a run does not load or whose manifest does not
    /// declare the hook as the route needs, `offline-refused` for a network plugin in offline
    /// mode, `unsupported` for a route of a kind that slopvac does not call yet, and `refused`
    /// for a refusal that no other status names, with its code in `code`.
    #[schemars(schema_with = "schema::route_status")]
    status: &'static str,
    /// The code a lint run reports for a `refused` route, such as `trust-env-invalid`. Null for
    /// every other status.
    #[schemars(schema_with = "schema::nullable_code")]
    code: Option<&'static str>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[schemars(transform = x_extensions)]
struct Binary {
    /// The running version.
    #[schemars(length(min = 1))]
    version: String,
    /// How this binary was installed. `unknown` when no channel matches.
    #[schemars(schema_with = "schema::install_method")]
    install_method: &'static str,
    /// The command that upgrades this install, or null when the channel is unknown.
    upgrade_command: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[schemars(transform = x_extensions)]
struct Platform {
    /// Operating system, as Rust reports it (`linux`, `macos`, `windows`).
    #[schemars(length(min = 1))]
    os: &'static str,
    /// CPU architecture, as Rust reports it (`x86_64`, `aarch64`).
    #[schemars(length(min = 1))]
    arch: &'static str,
}

/// What the cached update check says. Doctor reads the cache and starts no request in this
/// build.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(transform = x_extensions)]
struct Update {
    /// `enabled` or `disabled`. Disabled when `disabled_by` is set.
    #[schemars(schema_with = "schema::update_checks")]
    checks: &'static str,
    /// Why checks are off: offline mode, the CI variable, an opt-out variable, or
    /// `[network] update_check = false`. Null when enabled.
    #[schemars(schema_with = "schema::update_disabled_by")]
    disabled_by: Option<&'static str>,
    /// `available` when the cached latest release is newer than the running version, `current`
    /// when it is not, `unknown` when no cached answer exists or the cached version is not a
    /// semantic version.
    #[schemars(schema_with = "schema::update_state")]
    state: &'static str,
    /// The cached latest release version, or null.
    latest: Option<String>,
    /// Unix seconds of the cached check, or null.
    checked_at: Option<u64>,
}

/// Sticky offline mode (policies.md, section 1.3).
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(transform = x_extensions)]
struct Offline {
    effective: bool,
    /// Every source that turned offline on, in the order flag, env, config.
    #[schemars(schema_with = "schema::offline_sources")]
    sources: Vec<&'static str>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[schemars(transform = x_extensions)]
struct DoctorConfigFile {
    /// `explicit` for the file named with `--config`, `project` for the nearest config or a 2.x
    /// config that the search meets, `extends` for a file that an `extends` entry names. The set
    /// can grow.
    #[schemars(schema_with = "schema::config_layer")]
    layer: &'static str,
    #[schemars(with = "schema::PathText")]
    file: String,
    /// `ok` when the file reads, parses and passes validation. `legacy` for a 2.x file.
    /// `missing`, `unreadable` or `invalid` otherwise.
    status: SourceStatus,
    #[schemars(schema_with = "schema::nullable_message")]
    error: Option<String>,
    /// The code a run reports for the failure, such as `config-invalid-type`, which names its
    /// cause. Present when the status is not `ok`, and absent otherwise. It holds no file
    /// content.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(schema_with = "schema::code")]
    code: Option<&'static str>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[schemars(transform = x_extensions)]
struct Config {
    /// True when every listed source has status `ok`. True with no sources: the defaults apply.
    ok: bool,
    sources: Vec<DoctorConfigFile>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[schemars(rename = "LockedPlugin", transform = x_extensions)]
struct PluginEntry {
    #[schemars(length(min = 1))]
    id: String,
    #[schemars(length(min = 1))]
    version: String,
    #[schemars(schema_with = "schema::plugin_kind")]
    kind: &'static str,
    /// `recorded`: installed and intact. `in-place`: a project directory that a load reads in
    /// place, whatever it holds. `changed`: historical, from reports of versions that compared a
    /// project directory with a lock digest; doctor now reports such a directory `in-place`. `tampered`: installed
    /// but differs from its record. `not-installed`: absent from the store.
    #[schemars(schema_with = "schema::plugin_state")]
    state: &'static str,
    /// Whether the plugin loads as a lint run whose config lists it would load it. Present when
    /// the state is `recorded` or `in-place`, and absent otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Load")]
    load: Option<Load>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[schemars(rename = "PluginLoad", transform = x_extensions)]
struct Load {
    /// `loaded`: the plugin and the plugins it requires load. `refused`: the load refuses it,
    /// and `code` says why.
    #[schemars(schema_with = "schema::plugin_load_status")]
    status: &'static str,
    /// The code a lint run reports for the refusal, such as `plugin-untrusted`. Null when the
    /// plugin loads.
    #[schemars(schema_with = "schema::nullable_code")]
    code: Option<&'static str>,
    /// The code plugin that `plugins trust` clears, when a missing approval is the cause. It
    /// is the plugin itself or one it requires. Only the text report shows it.
    #[serde(skip)]
    #[schemars(skip)]
    awaiting_trust: Option<String>,
    /// The sentence that names the remedy of a refusal that has one. Only the text report shows
    /// it.
    #[serde(skip)]
    #[schemars(skip)]
    remedy: Option<String>,
}

impl Load {
    fn of(result: Result<(), load::Refusal>) -> Self {
        match result {
            Ok(()) => Self {
                status: "loaded",
                code: None,
                awaiting_trust: None,
                remedy: None,
            },
            Err(refusal) => Self {
                status: "refused",
                code: Some(refusal.code),
                awaiting_trust: refusal.awaiting_trust,
                remedy: refusal.remedy,
            },
        }
    }

    /// A refusal that the loader says only an approval is missing for: a normal state of an
    /// install, which `plugins trust` ends.
    const fn awaits_trust(&self) -> bool {
        self.awaiting_trust.is_some()
    }

    /// A refusal other than [`Load::awaits_trust`]: the plugin is broken, revoked or refused,
    /// or its launch cannot be trusted.
    const fn fails_the_check(&self) -> bool {
        self.code.is_some() && !self.awaits_trust()
    }
}

#[derive(Debug, Serialize, JsonSchema)]
#[schemars(inline, transform = x_extensions)]
struct Lock {
    #[schemars(with = "schema::PathText")]
    file: String,
    /// `absent` is not an error: a project need not use plugins.
    #[schemars(schema_with = "schema::lockfile_status")]
    status: &'static str,
    #[schemars(schema_with = "schema::nullable_message")]
    error: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[schemars(rename = "Plugins", transform = x_extensions)]
struct Plugins {
    lockfile: Lock,
    /// One entry per locked plugin, sorted by id. Empty unless the lockfile status is `ok`.
    items: Vec<PluginEntry>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[schemars(transform = x_extensions)]
struct PinnedKey {
    /// The registry host the key is pinned for, in ASCII lowercase, with a port other than 443
    /// when the pin names one. Pins are scoped by registry host and namespace (trust store
    /// version 2). Doctor reports a store that holds any other text as unreadable.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(schema_with = "schema::pin_registry")]
    registry: Option<String>,
    /// The pinned namespace, in the plugin id pattern. Doctor reports a store that holds any
    /// other text as unreadable.
    #[schemars(extend("pattern" = r"^[a-z][a-z0-9-]{0,63}(?![\s\S])"))]
    namespace: String,
    /// SHA-256 of the public key, 64 lowercase hex digits, derived by doctor from the stored
    /// key. The key itself is never printed.
    #[schemars(extend("pattern" = r"^[0-9a-f]{64}(?![\s\S])"))]
    fingerprint: String,
}

#[derive(Debug, Serialize, JsonSchema)]
#[schemars(transform = x_extensions)]
struct Trust {
    /// `absent` when no trust file exists yet.
    #[schemars(schema_with = "schema::trust_status")]
    status: &'static str,
    #[schemars(schema_with = "schema::nullable_message")]
    error: Option<String>,
    /// Number of recorded plugin approvals.
    trusted_plugins: usize,
    pinned_keys: Vec<PinnedKey>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[schemars(transform = x_extensions)]
struct Directory {
    /// Relative to the working directory when the directory is below it. Otherwise its location
    /// spelled from its source: `$SLOPVAC_CACHE_DIR`, `$XDG_<KIND>_HOME/slopvac` or the home
    /// default such as `~/.cache/slopvac`. `<unresolved>` when no home can be derived.
    #[schemars(with = "schema::PathText")]
    path: String,
    /// How the location was chosen: an environment variable name, or `default`.
    #[schemars(length(min = 1))]
    source: String,
    exists: bool,
    /// Total size of regular files found, or null when the directory does not exist. Counts at
    /// most 10000 entries.
    bytes: Option<u64>,
    /// True when the walk stopped at the entry limit, so `bytes` is a lower bound.
    truncated: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
#[schemars(transform = x_extensions)]
struct Directories {
    cache: Directory,
    data: Directory,
    state: Directory,
}

fn directory(located: &Located, cwd: &Path, walk_limit: usize) -> Directory {
    let Some(path) = &located.path else {
        return Directory {
            path: "<unresolved>".to_owned(),
            source: located.source.clone(),
            exists: false,
            bytes: None,
            truncated: false,
        };
    };
    let exists = path.is_dir();
    let (bytes, truncated) = if exists {
        let (b, t) = walk_size(path, walk_limit);
        (Some(b), t)
    } else {
        (None, false)
    };
    // A per-user directory is nearly always outside the working directory, and `<external>`
    // would print the same for all three, so its location is spelled from its source.
    let shown = match (inside(&cwd.join(path), cwd), &located.shown) {
        (Some(rel), _) => path_for_log(&cwd.join(rel), cwd),
        (None, Some(label)) => label.clone(),
        (None, None) => slopvac_fs::display_external(path),
    };
    Directory {
        // The working directory itself is the empty relative path; the schema wants a name.
        path: if shown.is_empty() {
            ".".to_owned()
        } else {
            shown
        },
        source: located.source.clone(),
        exists,
        bytes,
        truncated,
    }
}

/// Where `path` is below `cwd`, judged by where it resolves, not by how it is spelled: a
/// relative value is relative to the working directory, and a link before `..` is followed as
/// the size walk follows it. `None` when it is outside, or when that cannot be told for certain,
/// such as a `..` after a part that does not exist.
fn inside(path: &Path, cwd: &Path) -> Option<PathBuf> {
    let (path, cwd) = (
        slopvac_fs::resolve_physical(path)?,
        slopvac_fs::resolve_physical(cwd)?,
    );
    path.strip_prefix(&cwd).ok().map(Path::to_owned)
}

/// Total size of regular files below `root`, visiting at most `limit` entries. Links are not
/// followed. The flag is true when the limit stopped the walk.
fn walk_size(root: &Path, limit: usize) -> (u64, bool) {
    let mut total = 0u64;
    let mut visited = 0usize;
    let mut stack = vec![root.to_owned()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            visited += 1;
            if visited > limit {
                return (total, true);
            }
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                stack.push(entry.path());
            } else if meta.is_file() {
                total += meta.len();
            }
        }
    }
    (total, false)
}

fn plugin_state(state: &PluginState) -> &'static str {
    match state {
        PluginState::NotInstalled => "not-installed",
        PluginState::Recorded(_) => "recorded",
        PluginState::Tampered(_) => "tampered",
        PluginState::InPlace(_) => "in-place",
    }
}

/// Where a lockfile is wrong, with nothing the file said. The parser's own message can echo the
/// rejected value, so it is dropped (CWE-209). The plugins library keeps only the location.
fn lock_diagnostic(e: &LockError) -> String {
    e.diagnostic()
}

fn plugins_report(
    project_root: &Path,
    cwd: &Path,
    store_root: Option<&Path>,
    plugin_load: &dyn load::PluginLoad,
) -> Plugins {
    let lock_path = project_root.join(".slopvac").join("plugins.lock");
    let file = path_for_log(&lock_path, cwd);
    let lock = |status, error: Option<String>| Lock {
        file: file.clone(),
        status,
        error,
    };
    let empty = |lockfile| Plugins {
        lockfile,
        items: Vec::new(),
    };
    let text = match read_bounded(&lock_path, MAX_LOCK_BYTES) {
        Ok(Some(t)) => t,
        Ok(None) => return empty(lock("absent", None)),
        Err(problem) => {
            let why = match problem {
                ReadProblem::NotRegular => Doctor::LockNotRegular,
                ReadProblem::TooLarge => Doctor::LockTooLarge,
                ReadProblem::Io => Doctor::LockUnreadable,
            };
            return empty(lock("unreadable", Some(why.to_string())));
        }
    };
    let parsed = match Lockfile::parse(&text) {
        Ok(l) => l,
        Err(e) => return empty(lock("invalid", Some(lock_diagnostic(&e)))),
    };
    let Some(root) = store_root else {
        return empty(lock("unreadable", Some(Doctor::LockNoDataDir.to_string())));
    };
    match status(&Store::new(root), project_root, &parsed) {
        Ok(statuses) => Plugins {
            lockfile: lock("ok", None),
            items: parsed
                .plugins()
                .iter()
                .zip(statuses)
                .map(|(plugin, s)| PluginEntry {
                    id: plugin.id.to_string(),
                    version: plugin.version.to_string(),
                    kind: match plugin.kind {
                        PluginKind::Data => "data",
                        PluginKind::Code => "code",
                    },
                    state: plugin_state(&s.state),
                    load: matches!(s.state, PluginState::Recorded(_) | PluginState::InPlace(_))
                        .then(|| Load::of(plugin_load.load(project_root, &plugin.id))),
                })
                .collect(),
        },
        Err(_) => empty(lock(
            "unreadable",
            Some(Doctor::LockStoreUnreadable.to_string()),
        )),
    }
}

/// A pinned namespace: the plugin id pattern, `^[a-z][a-z0-9-]{0,63}$`.
fn is_namespace(s: &str) -> bool {
    let mut chars = s.chars();
    s.len() <= 64
        && chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn trust_report(state_dir: Option<&Path>) -> Trust {
    let none = |status, error: Option<Doctor>| Trust {
        status,
        error: error.map(|e| e.to_string()),
        trusted_plugins: 0,
        pinned_keys: Vec::new(),
    };
    let Some(dir) = state_dir else {
        return none("absent", None);
    };
    // The file name is the trust store's own (`trust.json`). The bytes come through doctor's
    // bounded reader: a FIFO or device cannot hang it, and a permission error is not "absent".
    let path = dir.join("trust.json");
    let text = match read_bounded(&path, MAX_STORE_FILE_BYTES) {
        Ok(None) => return none("absent", None),
        Ok(Some(t)) => t,
        Err(problem) => {
            let why = match problem {
                ReadProblem::NotRegular => Doctor::TrustNotRegular,
                ReadProblem::TooLarge => Doctor::TrustTooLarge,
                ReadProblem::Io => Doctor::TrustUnreadable,
            };
            return none("unreadable", Some(why));
        }
    };
    let invalid_pin = || none("unreadable", Some(Doctor::TrustInvalidPin));
    let snapshot = match parse_store(text.as_bytes(), &path) {
        Ok(snapshot) => snapshot,
        Err(e) if e.is_invalid_pin_key() => return invalid_pin(),
        Err(_) => return none("unreadable", Some(Doctor::TrustDamaged)),
    };
    // Nothing stored is printed as it stands. The key must parse, the fingerprint is derived from
    // it (a stored one must agree), and the namespace must look like a plugin id, so a hand-edited
    // file cannot put arbitrary text into the report (CWE-209).
    let mut pinned = Vec::new();
    for p in snapshot.pins {
        let Ok(key) = PublicKey::from_base64(&p.key) else {
            return invalid_pin();
        };
        let fingerprint = key.fingerprint();
        // The stored spelling is checked before it is normalized: normalization drops a
        // default port and leading zeros, which would hide `ghcr.io:000443`.
        if fingerprint != p.fingerprint
            || !is_namespace(&p.namespace)
            || !valid_registry(&p.registry)
        {
            return invalid_pin();
        }
        let registry = PinScope::new(&p.registry, &p.namespace)
            .registry()
            .to_owned();
        pinned.push(PinnedKey {
            registry: Some(registry),
            namespace: p.namespace,
            fingerprint,
        });
    }
    pinned.sort_by(|a, b| (&a.registry, &a.namespace).cmp(&(&b.registry, &b.namespace)));
    Trust {
        status: "ok",
        error: None,
        trusted_plugins: snapshot.records.len(),
        pinned_keys: pinned,
    }
}

/// Whether nothing needs attention (doctor.md, section 2.4): a plugin that only awaits
/// `plugins trust` does not count, and any other refused load does.
fn report_ok(config: &Config, plugins: &Plugins, trust: &Trust) -> bool {
    config.ok
        && !matches!(plugins.lockfile.status, "invalid" | "unreadable")
        && plugins.items.iter().all(|p| p.state != "tampered")
        && !plugins
            .items
            .iter()
            .any(|p| p.load.as_ref().is_some_and(Load::fails_the_check))
        && trust.status != "unreadable"
}

/// The offline section: every source that turned offline mode on, in the order flag, env,
/// config.
fn offline_section(i: &Inputs<'_>) -> Offline {
    let mut sources = Vec::new();
    if i.offline_flag {
        sources.push("flag");
    }
    if crate::offline::env_requests_offline(i.env) {
        sources.push("env");
    }
    if i.config.offline {
        sources.push("config");
    }
    Offline {
        effective: !sources.is_empty(),
        sources,
    }
}

/// Whether release `a` is newer than release `b` by semantic version precedence, which
/// ignores build metadata.
fn newer_release(a: &semver::Version, b: &semver::Version) -> bool {
    a.cmp_precedence(b) == std::cmp::Ordering::Greater
}

/// The update section from the cached answer, compared with the running `version`.
fn update_section(facts: &UpdateFacts, version: &str) -> Update {
    // A cached answer that is not a semantic version cannot be compared, so it counts as no
    // answer, and the text is not echoed.
    let cached = facts.cached_latest.as_ref().and_then(|(latest, at)| {
        semver::Version::parse(latest)
            .ok()
            .map(|v| (latest.clone(), v, *at))
    });
    let (state, latest, checked_at) = match cached {
        Some((latest, parsed, at)) => {
            let newer = semver::Version::parse(version)
                .is_ok_and(|current| newer_release(&parsed, &current));
            (
                if newer { "available" } else { "current" },
                Some(latest),
                Some(at),
            )
        }
        None => ("unknown", None, None),
    };
    Update {
        checks: if facts.disabled_by.is_some() {
            "disabled"
        } else {
            "enabled"
        },
        disabled_by: facts.disabled_by,
        state,
        latest,
        checked_at,
    }
}

/// The config section, with each source path redacted against `cwd`.
fn config_section(scan: &ConfigScan, cwd: &Path) -> Config {
    Config {
        ok: scan.sources.iter().all(|s| s.status == SourceStatus::Ok),
        sources: scan
            .sources
            .iter()
            .map(|s| DoctorConfigFile {
                layer: s.layer,
                file: path_for_log(&s.path, cwd),
                status: s.status,
                error: s.error.clone(),
                code: s.code,
            })
            .collect(),
    }
}

/// Build the report.
#[must_use]
pub fn build(i: &Inputs<'_>) -> Report {
    let scan = i.config;

    let offline = offline_section(i);
    let offline_on = offline.effective;

    // While the configuration does not resolve, no update check starts (config.md, section
    // 2.2), and the reason doctor names is `config`.
    let update_check = if scan.unresolved {
        Some(false)
    } else {
        scan.update_check
    };
    let cache = i.dirs.cache(i.env);
    let data = i.dirs.data(i.env);
    let state = i.dirs.state(i.env);

    let facts = i
        .update
        .facts(i.env, offline_on, update_check, cache.path.as_deref());
    let update = update_section(&facts, i.version);

    let project_root = scan
        .sources
        .first()
        .and_then(|s| s.path.parent())
        .map_or_else(|| i.cwd.to_owned(), Path::to_owned);

    let plugins = plugins_report(&project_root, i.cwd, data.path.as_deref(), i.plugin_load);
    let trust = trust_report(state.path.as_deref());

    let config = config_section(scan, i.cwd);

    let (routes, routes_ok) = routes_report(i.routes);
    let (reviewers, mut warnings) = reviewers_report(i.reviewers, &project_root, i.cwd);
    let revocations = i.revocation.facts(state.path.as_deref()).map(|facts| {
        let (section, more) = revocations_report(facts);
        warnings.extend(more);
        section
    });
    let revocations_ok = revocations.as_ref().is_none_or(|r| r.status != "invalid");
    let ok = report_ok(&config, &plugins, &trust) && routes_ok && revocations_ok;

    Report {
        schema_version: SCHEMA_VERSION,
        ok,
        slopvac: Binary {
            version: i.version.to_owned(),
            install_method: facts.install_method,
            upgrade_command: facts.upgrade_command,
        },
        platform: Platform {
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
        },
        update,
        offline,
        config,
        plugins,
        routes,
        reviewers,
        trust,
        revocations,
        directories: Directories {
            cache: directory(&cache, i.cwd, i.walk_limit),
            data: directory(&data, i.cwd, i.walk_limit),
            state: directory(&state, i.cwd, i.walk_limit),
        },
        warnings,
    }
}

/// The routes of the report, and whether none needs repair: a route that only awaits trust, or
/// that offline mode holds back, needs none.
fn routes_report(probe: &dyn RouteProbe) -> (Vec<RouteEntry>, bool) {
    let routes: Vec<RouteEntry> = probe
        .routes()
        .into_iter()
        .map(|r| RouteEntry {
            kind: r.kind,
            hook: r.hook,
            status: r.status,
            code: r.code,
        })
        .collect();
    let ok = routes
        .iter()
        .all(|r| matches!(r.status, "ready" | "untrusted" | "offline-refused"));
    (routes, ok)
}

/// The indent of a locked plugin under the lockfile line. It is layout, so the message holds no
/// leading space.
const PLUGIN_ITEM_INDENT: &str = "  ";

/// Append `message` and a line break to `out`.
fn push_line(out: &mut String, message: &Doctor) {
    out.push_str(&message.to_string());
    out.push('\n');
}

impl Report {
    /// Pretty JSON with a trailing newline.
    #[must_use]
    pub fn to_json(&self) -> String {
        let mut text = serde_json::to_string_pretty(self)
            .map(slopvac_sanitize::json_document)
            .expect("the report serialises");
        text.push('\n');
        text
    }

    /// A short human summary, one fact per line.
    #[must_use]
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        let binary = Doctor::LineBinary {
            version: self.slopvac.version.clone(),
            method: self.slopvac.install_method.to_owned(),
            os: self.platform.os.to_owned(),
            arch: self.platform.arch.to_owned(),
        };
        push_line(&mut out, &binary);
        self.text_update(&mut out);
        self.text_config(&mut out);
        self.text_plugins(&mut out);
        for route in &self.routes {
            let kind = route.kind.to_owned();
            let hook = slopvac_sanitize::line(&route.hook);
            let line = match route.code {
                Some(code) => Doctor::LineRouteRefused {
                    kind,
                    hook,
                    code: code.to_owned(),
                },
                None => Doctor::LineRoute {
                    kind,
                    hook,
                    status: route.status.to_owned(),
                },
            };
            push_line(&mut out, &line);
        }
        self.text_reviewers(&mut out);
        let trust = Doctor::LineTrust {
            status: self.trust.status.to_owned(),
            approvals: self.trust.trusted_plugins,
            pins: self.trust.pinned_keys.len(),
        };
        push_line(&mut out, &trust);
        self.text_revocations(&mut out);
        self.text_directories(&mut out);
        for warning in &self.warnings {
            let line = Doctor::LineWarning {
                code: warning.code.to_owned(),
                message: warning.message.clone(),
            };
            push_line(&mut out, &line);
        }
        let verdict = if self.ok {
            Doctor::LineOk
        } else {
            Doctor::LineProblems
        };
        push_line(&mut out, &verdict);
        out
    }

    /// Whether the cached latest release is older than the running version.
    fn cache_predates_build(&self) -> bool {
        let parse = |v: &str| semver::Version::parse(v).ok();
        match (
            self.update.latest.as_deref().and_then(parse),
            parse(&self.slopvac.version),
        ) {
            (Some(latest), Some(current)) => newer_release(&current, &latest),
            _ => false,
        }
    }

    /// The update, update check and offline lines.
    fn text_update(&self, out: &mut String) {
        for line in self.update_lines() {
            push_line(out, &line);
        }
    }

    /// The update, update check and offline lines, as messages.
    fn update_lines(&self) -> Vec<Doctor> {
        let mut lines = Vec::new();
        let update = match (&self.update.latest, self.update.state) {
            (Some(latest), "available") => {
                let latest = latest.clone();
                match self.slopvac.upgrade_command.as_deref() {
                    Some(command) => Doctor::LineUpdateAvailableUpgrade {
                        latest,
                        command: command.to_owned(),
                    },
                    None => Doctor::LineUpdateAvailableReleases {
                        latest,
                        url: slopvac_update::install::RELEASES_URL.to_owned(),
                    },
                }
            }
            (Some(latest), _) if self.cache_predates_build() => Doctor::LineUpdateOlder {
                latest: latest.clone(),
            },
            (Some(latest), _) => Doctor::LineUpdateCurrent {
                latest: latest.clone(),
            },
            (None, _) => Doctor::LineUpdateNone,
        };
        lines.push(update);
        // `config` covers a config that turns the check off and one that does not resolve
        // (doctor.md, section 2.1). Only the first is a choice, so the line tells them apart.
        match self.update.disabled_by {
            Some("config") if !self.config.ok => lines.push(Doctor::LineUpdateOffUnresolved),
            Some(why) => lines.push(Doctor::LineUpdateOff {
                reason: why.to_owned(),
            }),
            None => {}
        }
        if self.offline.effective {
            lines.push(Doctor::LineOffline {
                sources: self.offline.sources.join(", "),
            });
        }
        lines
    }

    /// One line for each config source, or the line that says there is none.
    fn text_config(&self, out: &mut String) {
        if self.config.sources.is_empty() {
            push_line(out, &Doctor::LineConfigNone);
        }
        for s in &self.config.sources {
            let status = serde_json::to_value(s.status)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default();
            let (layer, path) = (s.layer.to_owned(), slopvac_sanitize::line(&s.file));
            let source = match &s.error {
                Some(error) => Doctor::LineConfigSourceError {
                    layer,
                    path,
                    status,
                    error: error.clone(),
                    code: s.code.unwrap_or_default().to_owned(),
                },
                None => Doctor::LineConfigSource {
                    layer,
                    path,
                    status,
                },
            };
            push_line(out, &source);
        }
    }

    /// The lockfile line and one indented line for each locked plugin.
    fn text_plugins(&self, out: &mut String) {
        let lock = &self.plugins.lockfile;
        let (path, status) = (slopvac_sanitize::line(&lock.file), lock.status.to_owned());
        let line = match &lock.error {
            Some(error) => Doctor::LinePluginsError {
                path,
                status,
                error: error.clone(),
            },
            None => Doctor::LinePlugins { path, status },
        };
        push_line(out, &line);
        for p in &self.plugins.items {
            let (id, version, kind, state) = (
                p.id.clone(),
                p.version.clone(),
                p.kind.to_owned(),
                p.state.to_owned(),
            );
            let item = match &p.load {
                None => Doctor::LinePluginItem {
                    id,
                    version,
                    kind,
                    state,
                },
                Some(Load { code: None, .. }) => Doctor::LinePluginItemLoaded {
                    id,
                    version,
                    kind,
                    state,
                },
                // The advice names the code plugin that `plugins trust` takes, which is a
                // dependency when the entry is a data plugin that requires it.
                Some(Load {
                    awaiting_trust: Some(trust),
                    ..
                }) => Doctor::LinePluginItemAwaitingTrust {
                    id,
                    version,
                    kind,
                    state,
                    trust: trust.clone(),
                },
                Some(Load {
                    code: Some(code), ..
                }) => Doctor::LinePluginItemRefused {
                    id,
                    version,
                    kind,
                    state,
                    code: (*code).to_owned(),
                },
            };
            out.push_str(PLUGIN_ITEM_INDENT);
            push_line(out, &item);
            if let Some(Load {
                remedy: Some(remedy),
                ..
            }) = &p.load
            {
                out.push_str(PLUGIN_ITEM_INDENT);
                out.push_str(PLUGIN_ITEM_INDENT);
                push_line(
                    out,
                    &Doctor::LinePluginItemRemedy {
                        remedy: remedy.clone(),
                    },
                );
            }
        }
    }

    /// One line for each reviewer agent file.
    fn text_reviewers(&self, out: &mut String) {
        for r in &self.reviewers {
            let (harness, path) = (r.harness.to_owned(), slopvac_sanitize::line(&r.file));
            let line = match (&r.model, r.model_set) {
                (Some(model), _) => Doctor::LineReviewer {
                    harness,
                    path,
                    model: model.clone(),
                },
                (None, true) => Doctor::LineReviewerHidden { harness, path },
                (None, false) => Doctor::LineReviewerUnset { harness, path },
            };
            push_line(out, &line);
        }
    }

    /// The revocation line, when the report has the section.
    fn text_revocations(&self, out: &mut String) {
        let Some(r) = &self.revocations else {
            return;
        };
        let status = r.status.to_owned();
        let line = match (&r.error, &r.issued, &r.expires) {
            (Some(error), _, _) => Doctor::LineRevocationsError {
                status,
                error: error.clone(),
            },
            (None, Some(issued), Some(expires)) => Doctor::LineRevocationsList {
                status,
                issued: issued.clone(),
                expires: expires.clone(),
                fetched: r.fetched_at.clone().unwrap_or_default(),
            },
            _ => Doctor::LineRevocations { status },
        };
        push_line(out, &line);
    }

    /// One line for each per-user directory.
    fn text_directories(&self, out: &mut String) {
        for (name, d) in [
            ("cache", &self.directories.cache),
            ("data", &self.directories.data),
            ("state", &self.directories.state),
        ] {
            let (name, path) = (name.to_owned(), slopvac_sanitize::line(&d.path));
            let line = match (d.exists, d.bytes) {
                (false, _) => Doctor::DirAbsent { name, path },
                (true, None) => Doctor::DirPresent { name, path },
                (true, Some(bytes)) if d.truncated => {
                    Doctor::DirSizedTruncated { name, path, bytes }
                }
                (true, Some(bytes)) => Doctor::DirSized { name, path, bytes },
            };
            push_line(out, &line);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::env::MapEnv;

    struct Fixed {
        cached_latest: Option<(String, u64)>,
        disabled_by: Option<&'static str>,
    }

    impl UpdateProbe for Fixed {
        fn facts(&self, _: &dyn Env, _: bool, _: Option<bool>, _: Option<&Path>) -> UpdateFacts {
            UpdateFacts {
                install_method: "homebrew",
                upgrade_command: Some("brew upgrade slopvac/tap/slopvac".into()),
                disabled_by: self.disabled_by,
                cached_latest: self.cached_latest.clone(),
            }
        }
    }

    fn report(version: &str, cached: Option<&str>) -> Report {
        report_with_checks(version, cached, None)
    }

    /// As [`report`], with update checks turned off by `disabled_by`.
    fn report_with_checks(
        version: &str,
        cached: Option<&str>,
        disabled_by: Option<&'static str>,
    ) -> Report {
        let env = MapEnv::default();
        build(&Inputs {
            env: &env,
            cwd: Path::new("/nonexistent-cwd"),
            offline_flag: false,
            version,
            update: &Fixed {
                cached_latest: cached.map(|v| (v.to_owned(), 7)),
                disabled_by,
            },
            config: &ConfigScan::default(),
            dirs: &dirs::SharedDirs,
            walk_limit: WALK_LIMIT,
            plugin_load: &Loads,
            routes: &NoRoutes,
            reviewers: &NoReviewers,
            revocation: &NoRevocations,
        })
    }

    /// Fixed revocation facts.
    struct Revs(RevocationFacts);

    impl RevocationProbe for Revs {
        fn facts(&self, _: Option<&Path>) -> Option<RevocationFacts> {
            Some(self.0.clone())
        }
    }

    fn revocations(facts: RevocationFacts) -> serde_json::Value {
        let env = MapEnv::default();
        let report = build(&Inputs {
            env: &env,
            cwd: Path::new("/nonexistent-cwd"),
            offline_flag: false,
            version: "3.0.0",
            update: &Fixed {
                cached_latest: None,
                disabled_by: None,
            },
            config: &ConfigScan::default(),
            dirs: &dirs::SharedDirs,
            walk_limit: WALK_LIMIT,
            plugin_load: &Loads,
            routes: &NoRoutes,
            reviewers: &NoReviewers,
            revocation: &Revs(facts),
        });
        serde_json::from_str(&report.to_json()).unwrap()
    }

    fn listed(status: &'static str, days_left: i64) -> RevocationFacts {
        RevocationFacts {
            status,
            issued: Some("2026-11-12T00:00:00Z".into()),
            expires: Some("2026-12-12T00:00:00Z".into()),
            fetched_at: Some("2026-11-13T00:00:00Z".into()),
            days_left: Some(days_left),
        }
    }

    fn warning_codes(doc: &serde_json::Value) -> Vec<String> {
        doc["warnings"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|w| w["code"].as_str().unwrap().to_owned())
            .collect()
    }

    /// Missing, expired and soon-expiring lists are warnings that leave `ok` alone; a cache
    /// that does not verify makes `ok` false.
    #[test]
    fn the_revocation_list_state_gives_its_warning_and_only_an_invalid_cache_fails() {
        for (facts, ok, codes) in [
            (listed("ok", 20), true, &[][..]),
            (listed("ok", 7), true, &[][..]),
            (listed("ok", 6), true, &["doctor-revocations-expiring"][..]),
            (listed("ok", 0), true, &["doctor-revocations-expiring"][..]),
            (listed("expired", -3), true, &["revocation-list-stale"][..]),
            (
                RevocationFacts::absent(),
                true,
                &["revocation-list-missing"][..],
            ),
            (RevocationFacts::invalid(), false, &[][..]),
        ] {
            let status = facts.status;
            let doc = revocations(facts);
            assert_eq!(doc["ok"], ok, "{status}: {doc}");
            assert_eq!(doc["revocations"]["status"], status);
            assert_eq!(warning_codes(&doc), codes, "{status}: {doc}");
            assert_eq!(
                doc["revocations"]["error"].is_string(),
                status == "invalid",
                "{doc}"
            );
        }
    }

    /// A load that every plugin passes. The unit reports here reach no lockfile.
    struct Loads;

    impl load::PluginLoad for Loads {
        fn load(&self, _: &Path, _: &slopvac_plugins::lock::PluginId) -> Result<(), load::Refusal> {
            Ok(())
        }
    }

    fn entry(state: &'static str, load: Option<Result<(), load::Refusal>>) -> PluginEntry {
        PluginEntry {
            id: "acme".into(),
            version: "1.0.0".into(),
            kind: "code",
            state,
            load: load.map(Load::of),
        }
    }

    /// A refusal that only an approval of the code plugin `trust` is missing for.
    fn awaiting(trust: &str) -> load::Refusal {
        load::Refusal {
            code: "plugin-untrusted",
            awaiting_trust: Some(trust.to_owned()),
            remedy: None,
        }
    }

    #[test]
    fn the_load_of_a_plugin_is_in_its_entry_and_its_line_and_absent_without_a_load() {
        let mut r = report("3.0.0", None);
        r.plugins.items = vec![
            entry("recorded", Some(Ok(()))),
            entry("in-place", Some(Err(awaiting("base")))),
            entry(
                "recorded",
                Some(Err(load::Refusal::other("plugin-revoked"))),
            ),
            entry("tampered", None),
        ];
        let json: serde_json::Value = serde_json::from_str(&r.to_json()).unwrap();
        let items = &json["plugins"]["items"];
        assert_eq!(
            items[0]["load"],
            serde_json::json!({"status": "loaded", "code": null})
        );
        assert_eq!(
            items[1]["load"],
            serde_json::json!({"status": "refused", "code": "plugin-untrusted"})
        );
        assert!(items[3].get("load").is_none(), "{}", items[3]);
        let text = r.to_text();
        assert!(
            text.contains("  acme 1.0.0 (code) recorded, loads\n"),
            "{text}"
        );
        assert!(
            text.contains(
                "  acme 1.0.0 (code) in-place, awaiting trust: run `slopvac plugins trust base`\n"
            ),
            "{text}"
        );
        assert!(
            text.contains("  acme 1.0.0 (code) recorded, refused: plugin-revoked\n"),
            "{text}"
        );
        assert!(text.contains("  acme 1.0.0 (code) tampered\n"), "{text}");
    }

    /// The text report escapes the lockfile and directory paths once; the JSON keeps them raw.
    #[test]
    fn the_text_report_escapes_the_lockfile_and_directory_paths_and_the_json_keeps_them() {
        let mut r = report("3.0.0", None);
        r.plugins.lockfile.file = "lock\u{1b}[31m.toml".to_owned();
        r.directories.cache.path = "cache\u{1b}dir".to_owned();
        r.directories.cache.exists = true;
        let text = r.to_text();
        assert!(!text.contains('\u{1b}'), "{text:?}");
        assert!(text.contains("lock\\u{1b}[31m.toml"), "{text}");
        assert!(text.contains("cache\\u{1b}dir"), "{text}");
        assert!(!text.contains("\\\\u{1b}"), "{text}");
        let json: serde_json::Value = serde_json::from_str(&r.to_json()).unwrap();
        assert_eq!(json["plugins"]["lockfile"]["file"], "lock\u{1b}[31m.toml");
        assert_eq!(json["directories"]["cache"]["path"], "cache\u{1b}dir");
    }

    #[test]
    fn only_a_refusal_other_than_awaiting_trust_fails_the_check() {
        assert!(!Load::of(Ok(())).fails_the_check());
        assert!(!Load::of(Err(awaiting("acme"))).fails_the_check());
        // The code alone does not decide: a launch that no trust covers has the same code.
        assert!(Load::of(Err(load::Refusal::other("plugin-untrusted"))).fails_the_check());
        assert!(Load::of(Err(load::Refusal::other("plugin-revoked"))).fails_the_check());
    }

    #[test]
    fn update_state_compares_semantic_versions_not_strings() {
        // "3.10.0" sorts before "3.9.0" as text but is newer.
        for (current, cached, state) in [
            ("3.9.0", "3.10.0", "available"),
            ("3.10.0", "3.9.0", "current"),
            ("3.0.0", "3.0.0", "current"),
            ("3.0.0-rc.1", "3.0.0", "available"),
            ("3.0.0", "garbage", "unknown"),
            // Build metadata has no precedence.
            ("3.0.0+local", "3.0.0", "current"),
            ("3.0.0", "3.0.0+other", "current"),
        ] {
            let r = report(current, Some(cached));
            assert_eq!(r.update.state, state, "{current} vs {cached}");
        }
        assert_eq!(report("3.0.0", None).update.state, "unknown");
    }

    /// A report built over `dir` as the cache directory, with the given walk limit.
    fn cache_report(dir: &Path, walk_limit: usize) -> Report {
        struct Dirs(PathBuf);
        impl super::Dirs for Dirs {
            fn cache(&self, _: &dyn Env) -> Located {
                Located::at(self.0.clone(), "test")
            }
            fn data(&self, _: &dyn Env) -> Located {
                Located::unresolved()
            }
            fn state(&self, _: &dyn Env) -> Located {
                Located::unresolved()
            }
        }
        let env = MapEnv::default();
        build(&Inputs {
            env: &env,
            cwd: Path::new("/nonexistent-cwd"),
            offline_flag: false,
            version: "3.0.0",
            update: &Fixed {
                cached_latest: None,
                disabled_by: None,
            },
            config: &ConfigScan::default(),
            dirs: &Dirs(dir.to_owned()),
            walk_limit,
            plugin_load: &Loads,
            routes: &NoRoutes,
            reviewers: &NoReviewers,
            revocation: &NoRevocations,
        })
    }

    /// The cache entry of a report built over `dir` with the given walk limit.
    fn cache_entry(dir: &Path, walk_limit: usize) -> serde_json::Value {
        let json = cache_report(dir, walk_limit).to_json();
        serde_json::from_str::<serde_json::Value>(&json).unwrap()["directories"]["cache"].clone()
    }

    #[test]
    fn the_text_summary_marks_a_size_that_stopped_at_the_walk_limit() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["a", "b", "c", "d", "e"] {
            std::fs::write(dir.path().join(name), b"xy").unwrap();
        }
        let end = |limit| {
            let text = cache_report(dir.path(), limit).to_text();
            let line = text.lines().find(|l| l.starts_with("cache dir: ")).unwrap();
            line.rsplit_once(" (").unwrap().1.to_owned()
        };
        // The path is a temporary one, so only the parenthesised end of the line is pinned.
        assert_eq!(end(5), "exists, 10 bytes)");
        assert_eq!(end(3), "exists, 6 bytes+)");
    }

    /// The cache line claims no fresh check: with update checks off, the cached answer is only
    /// what the last check found, and the next line says the checks are off.
    #[rstest::rstest]
    #[case::checks_on_cached(
        Some("3.0.0"),
        None,
        &["update: no newer release known (last check found 3.0.0)"]
    )]
    #[case::checks_off_cached(
        Some("3.0.0"),
        Some("config"),
        &[
            "update: no newer release known (last check found 3.0.0)",
            "update checks: off (config)",
        ]
    )]
    #[case::checks_on_no_cache(None, None, &["update: no cached check"])]
    #[case::checks_off_no_cache(
        None,
        Some("config"),
        &["update: no cached check", "update checks: off (config)"]
    )]
    fn the_text_summary_update_lines_hold_for_each_check_and_cache_state(
        #[case] cached: Option<&str>,
        #[case] disabled_by: Option<&'static str>,
        #[case] expected: &[&str],
    ) {
        let text = report_with_checks("3.0.0", cached, disabled_by).to_text();
        let lines: Vec<&str> = text.lines().collect();
        // From the first update line to the last, so the lines are pinned as neighbours.
        let first = lines.iter().position(|l| l.starts_with("update")).unwrap();
        let last = lines.iter().rposition(|l| l.starts_with("update")).unwrap();
        assert_eq!(&lines[first..=last], expected, "{text}");
    }

    /// A directory is placed by where it is, not by how its variable spells it: a relative
    /// value inside the working directory prints relative, and `..` that leaves it prints the
    /// label of its source.
    #[test]
    fn a_directory_label_follows_where_the_directory_is() {
        let cwd = Path::new("/nonexistent-cwd/project");
        let shown = |path: &str| {
            let located = Located::at(PathBuf::from(path), "SLOPVAC_CACHE_DIR")
                .shown_as("$SLOPVAC_CACHE_DIR".to_owned());
            directory(&located, cwd, WALK_LIMIT).path
        };
        assert_eq!(shown("cache"), "cache");
        assert_eq!(shown("/nonexistent-cwd/project/cache"), "cache");
        assert_eq!(
            shown("/nonexistent-cwd/project/../outside"),
            "$SLOPVAC_CACHE_DIR"
        );
        assert_eq!(shown("/elsewhere/slopvac"), "$SLOPVAC_CACHE_DIR");
    }

    /// A link before `..` is placed by where it leads, as the size walk reads it: the
    /// spelling `link/../state` stays in the working directory, but the directory read is
    /// beside the link's target, outside it, so the report prints the label of its source.
    #[cfg(unix)]
    #[test]
    fn a_link_before_dotdot_is_placed_where_it_leads() {
        let root = tempfile::tempdir().unwrap();
        let (cwd, outside) = (root.path().join("project"), root.path().join("outside"));
        std::fs::create_dir_all(cwd.join("state")).unwrap();
        std::fs::create_dir_all(outside.join("target")).unwrap();
        std::fs::create_dir_all(outside.join("state")).unwrap();
        std::os::unix::fs::symlink(outside.join("target"), cwd.join("link")).unwrap();
        let shown = |path: &str| {
            let located = Located::at(PathBuf::from(path), "SLOPVAC_CACHE_DIR")
                .shown_as("$SLOPVAC_CACHE_DIR".to_owned());
            directory(&located, &cwd, WALK_LIMIT).path
        };
        assert_eq!(shown("link/../state"), "$SLOPVAC_CACHE_DIR");
        assert_eq!(shown("state"), "state");
        assert_eq!(shown("link"), "$SLOPVAC_CACHE_DIR");
    }

    /// No variable at all, and an account home, as a shell started without `HOME` has.
    struct AccountHome(PathBuf);

    impl Env for AccountHome {
        fn var(&self, _: &str) -> Option<String> {
            None
        }
        fn stdout_is_terminal(&self) -> bool {
            false
        }
        fn home_dir(&self) -> Option<PathBuf> {
            Some(self.0.clone())
        }
    }

    /// Without `HOME` or `XDG_STATE_HOME`, doctor reads the state directory below the account
    /// home, as the plugin commands do, so a damaged revocation cache there is `invalid`, not
    /// an `absent` list that was never looked for.
    #[test]
    fn without_home_the_account_home_gives_the_state_dir_the_plugin_commands_use() {
        let home = tempfile::tempdir().unwrap();
        let env = AccountHome(home.path().to_owned());
        let state = home.path().join(".local/state/slopvac");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::write(state.join("revocations.json"), b"{\"schema_version\":1}").unwrap();

        let located = dirs::SharedDirs.state(&env);
        assert_eq!(located.path.as_deref(), Some(state.as_path()));
        assert_eq!(located.source, "default");
        assert_eq!(located.shown.as_deref(), Some("~/.local/state/slopvac"));
        let plugins = crate::run::plugin_dirs(&env, home.path().to_owned()).unwrap();
        assert_eq!(plugins.state_dir, state);

        let report = build(&Inputs {
            env: &env,
            cwd: Path::new("/nonexistent-cwd"),
            offline_flag: false,
            version: "3.0.0",
            update: &Fixed {
                cached_latest: None,
                disabled_by: None,
            },
            config: &ConfigScan::default(),
            dirs: &dirs::SharedDirs,
            walk_limit: WALK_LIMIT,
            plugin_load: &Loads,
            routes: &NoRoutes,
            reviewers: &NoReviewers,
            revocation: &revocation::CachedRevocations::at("2026-12-05T00:00:00Z".to_owned()),
        });
        let doc: serde_json::Value = serde_json::from_str(&report.to_json()).unwrap();
        assert_eq!(doc["revocations"]["status"], "invalid", "{doc}");
        assert_eq!(doc["directories"]["state"]["source"], "default", "{doc}");
        assert_eq!(doc["directories"]["state"]["exists"], true, "{doc}");
    }

    /// Reviewers with a printable model, a model doctor does not print and no model.
    struct ThreeReviewers;

    impl ReviewerProbe for ThreeReviewers {
        fn reviewers(&self, _: &Path) -> Reviewers {
            let line = |harness, model: Option<&str>| ReviewerLine {
                harness,
                path: PathBuf::from(format!(".{harness}/agents/slopvac-reviewer.md")),
                model: model.map(str::to_owned),
            };
            Reviewers {
                lines: vec![
                    line("claude", Some("opus")),
                    line("opencode", Some("bad model")),
                    line("pi", None),
                ],
                unreadable: vec![],
            }
        }
    }

    /// Each reviewer state has its own registered line.
    #[test]
    fn each_reviewer_line_says_whether_its_model_is_shown_hidden_or_unset() {
        let env = MapEnv::default();
        let text = build(&Inputs {
            env: &env,
            cwd: Path::new("/nonexistent-cwd"),
            offline_flag: false,
            version: "3.0.0",
            update: &Fixed {
                cached_latest: None,
                disabled_by: None,
            },
            config: &ConfigScan::default(),
            dirs: &dirs::SharedDirs,
            walk_limit: WALK_LIMIT,
            plugin_load: &Loads,
            routes: &NoRoutes,
            reviewers: &ThreeReviewers,
            revocation: &NoRevocations,
        })
        .to_text();
        let lines: Vec<&str> = text
            .lines()
            .filter(|l| l.starts_with("reviewer "))
            .collect();
        assert_eq!(
            lines,
            [
                "reviewer claude: .claude/agents/slopvac-reviewer.md (model opus)",
                "reviewer opencode: .opencode/agents/slopvac-reviewer.md (model not shown)",
                "reviewer pi: .pi/agents/slopvac-reviewer.md (no model)",
            ]
        );
        // The state is in the registered template, not in a value passed to it.
        let templates: Vec<(&str, &str)> = message_entries()
            .iter()
            .filter(|e| e.code.starts_with("cli-doctor-line-reviewer-"))
            .map(|e| (e.code, e.template))
            .collect();
        assert_eq!(
            templates,
            [
                (
                    "cli-doctor-line-reviewer-unset",
                    "reviewer {harness}: {path} (no model)"
                ),
                (
                    "cli-doctor-line-reviewer-hidden",
                    "reviewer {harness}: {path} (model not shown)"
                ),
            ]
        );
    }

    /// A cache older than the build does not read as an up-to-date answer.
    #[test]
    fn the_update_line_says_when_the_cached_release_is_older_than_the_build() {
        let r = report("3.0.0-rc.12", Some("2.18.1"));
        assert_eq!(r.update.state, "current");
        assert_eq!(
            r.update_lines()[0],
            Doctor::LineUpdateOlder {
                latest: "2.18.1".into()
            }
        );
    }

    /// A build that differs from the cached release only in build metadata is the same release.
    #[test]
    fn build_metadata_does_not_make_the_build_newer_than_the_cache() {
        let r = report("3.0.0+local", Some("3.0.0"));
        assert_eq!(
            r.update_lines()[0],
            Doctor::LineUpdateCurrent {
                latest: "3.0.0".into()
            }
        );
    }

    /// `config` turns checks off for a config that says so and for one that does not resolve;
    /// the line tells them apart.
    #[test]
    fn the_update_off_line_names_a_config_that_does_not_resolve() {
        let mut r = report("3.0.0", None);
        r.update.disabled_by = Some("config");
        assert_eq!(
            r.update_lines()[1],
            Doctor::LineUpdateOff {
                reason: "config".into()
            }
        );
        r.config.ok = false;
        assert_eq!(r.update_lines()[1], Doctor::LineUpdateOffUnresolved);
    }

    #[test]
    fn the_walk_limit_reaches_the_report_as_a_lower_bound_and_a_flag() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["a", "b", "c", "d", "e"] {
            std::fs::write(dir.path().join(name), b"xy").unwrap();
        }
        // Five files of two bytes each: a limit of five sees them all.
        let whole = cache_entry(dir.path(), 5);
        assert_eq!(whole["bytes"], 10);
        assert_eq!(whole["truncated"], false);
        // A limit of three stops early: three files were counted, and the report says so.
        let cut = cache_entry(dir.path(), 3);
        assert_eq!(cut["bytes"], 6);
        assert_eq!(cut["truncated"], true);
    }

    #[test]
    fn directories_use_up_entries_but_add_no_bytes() {
        // x, x/y and x/y/f are three entries. Only f has a size.
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("x/y")).unwrap();
        std::fs::write(dir.path().join("x/y/f"), b"123").unwrap();
        let exact = cache_entry(dir.path(), 3);
        assert_eq!(exact["bytes"], 3);
        assert_eq!(exact["truncated"], false);
        // At two, the walk stops before it reaches the file, so no bytes are counted.
        let cut = cache_entry(dir.path(), 2);
        assert_eq!(cut["bytes"], 0);
        assert_eq!(cut["truncated"], true);
    }

    #[test]
    fn lock_diagnostics_keep_only_known_keys_and_indexes() {
        let err = |pointer: &str| LockError {
            pointer: pointer.to_owned(),
            message: "echoes LEAK".to_owned(),
        };
        for (pointer, want) in [
            ("", "not a valid lockfile"),
            ("/plugins/12/digest", "invalid value at /plugins/12/digest"),
            ("/plugins/0/LEAK", "invalid value at /plugins/0/*"),
            (
                "/plugins/0/signature/key_id",
                "invalid value at /plugins/0/signature/key_id",
            ),
            ("/plugins/9999999", "invalid value at /plugins/*"),
        ] {
            assert_eq!(lock_diagnostic(&err(pointer)), want, "{pointer}");
        }
    }

    #[test]
    fn the_text_summary_names_the_upgrade_command_for_an_available_update() {
        let text = report("3.0.0", Some("3.1.0")).to_text();
        assert!(
            text.contains(
                "update: 3.1.0 is available. Upgrade with `brew upgrade slopvac/tap/slopvac`."
            ),
            "{text}"
        );
    }
}
