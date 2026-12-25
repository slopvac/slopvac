//! The text of `slopvac doctor`: the fixed `error` messages of the report and the lines of the
//! text report, as a message catalog.
//!
//! A line holds no trailing newline. The report writes it. A `{path}` is already redacted by
//! `path_for_log`, and every other argument is a closed id, a count, or a fixed value.

use slopvac_messages::{Catalog, Entry};

/// One fixed message or line of the doctor report.
#[derive(Debug, Clone, PartialEq, Eq, Catalog)]
pub(super) enum Doctor {
    /// The lockfile is not a regular file.
    #[code("cli-doctor-lock-not-regular")]
    #[text("not a regular file")]
    LockNotRegular,
    /// The lockfile is over the size limit.
    #[code("cli-doctor-lock-too-large")]
    #[text("larger than the lockfile limit")]
    LockTooLarge,
    /// The lockfile cannot be read.
    #[code("cli-doctor-lock-unreadable")]
    #[text("cannot read the file")]
    LockUnreadable,
    /// No data directory could be derived, so the plugin store has no root.
    #[code("cli-doctor-lock-no-data-dir")]
    #[text("plugin store: no data directory could be derived")]
    LockNoDataDir,
    /// The plugin store cannot be read.
    #[code("cli-doctor-lock-store-unreadable")]
    #[text("plugin store: cannot read the installed plugins")]
    LockStoreUnreadable,
    /// The trust store is not a regular file.
    #[code("cli-doctor-trust-not-regular")]
    #[text("the trust store is not a regular file")]
    TrustNotRegular,
    /// The trust store is over the size the reader accepts.
    #[code("cli-doctor-trust-too-large")]
    #[text("the trust store is larger than the reader accepts")]
    TrustTooLarge,
    /// The trust store cannot be read.
    #[code("cli-doctor-trust-unreadable")]
    #[text("the trust store cannot be read")]
    TrustUnreadable,
    /// The trust store does not parse.
    #[code("cli-doctor-trust-damaged")]
    #[text("the trust store is damaged")]
    TrustDamaged,
    /// A pinned key in the trust store does not check out.
    #[code("cli-doctor-trust-invalid-pin")]
    #[text("the trust store holds an invalid pinned key")]
    TrustInvalidPin,
    /// The first line of the text report.
    #[code("cli-doctor-line-binary")]
    #[text("slopvac {version} ({method}) on {os}/{arch}")]
    LineBinary {
        /// The running version.
        version: String,
        /// The install method id.
        method: String,
        /// The operating system, as Rust reports it.
        os: String,
        /// The CPU architecture, as Rust reports it.
        arch: String,
    },
    /// A newer release is cached, and the install has an upgrade command.
    #[code("cli-doctor-line-update-available-upgrade")]
    #[text("update: {latest} is available. Upgrade with `{command}`.")]
    LineUpdateAvailableUpgrade {
        /// The cached latest version, which parsed as a semantic version.
        latest: String,
        /// The upgrade command of the install method, a fixed value.
        command: String,
    },
    /// A newer release is cached, and the install has no upgrade command.
    #[code("cli-doctor-line-update-available-releases")]
    #[text("update: {latest} is available. See {url}.")]
    LineUpdateAvailableReleases {
        /// The cached latest version, which parsed as a semantic version.
        latest: String,
        /// The releases page, a fixed value.
        url: String,
    },
    /// The cached release is not newer than the running version. The line claims no fresh
    /// check, so it stays true when update checks are off.
    #[code("cli-doctor-line-update-current")]
    #[text("update: no newer release known (last check found {latest})")]
    LineUpdateCurrent {
        /// The cached latest version, which parsed as a semantic version.
        latest: String,
    },
    /// The cached release is older than the running version, so the cache predates this build.
    #[code("cli-doctor-line-update-older")]
    #[text("update: this build is newer than the latest known release ({latest})")]
    LineUpdateOlder {
        /// The cached latest version, which parsed as a semantic version.
        latest: String,
    },
    /// No usable cached update check.
    #[code("cli-doctor-line-update-none")]
    #[text("update: no cached check")]
    LineUpdateNone,
    /// Update checks are off.
    #[code("cli-doctor-line-update-off")]
    #[text("update checks: off ({reason})")]
    LineUpdateOff {
        /// The id of the reason: `offline`, `ci`, `env` or `config`.
        reason: String,
    },
    /// Update checks are off because the configuration does not resolve, not because it turns
    /// them off.
    #[code("cli-doctor-line-update-off-unresolved")]
    #[text("update checks: off (the configuration does not resolve)")]
    LineUpdateOffUnresolved,
    /// Offline mode is on.
    #[code("cli-doctor-line-offline")]
    #[text("offline: on ({sources})")]
    LineOffline {
        /// The ids of the sources that turned it on, joined with a comma and a space.
        sources: String,
    },
    /// No config file was found.
    #[code("cli-doctor-line-config-none")]
    #[text("config: none found, defaults apply")]
    LineConfigNone,
    /// A config source that has no error message.
    #[code("cli-doctor-line-config-source")]
    #[text("config {layer}: {path} {status}")]
    LineConfigSource {
        /// The layer id: `explicit`, `project` or `extends`.
        layer: String,
        /// The file, already redacted by `path_for_log`.
        path: String,
        /// The status id.
        status: String,
    },
    /// A config source with an error message.
    #[code("cli-doctor-line-config-source-error")]
    #[text("config {layer}: {path} {status}: {error} [{code}]")]
    LineConfigSourceError {
        /// The layer id: `explicit`, `project` or `extends`.
        layer: String,
        /// The file, already redacted by `path_for_log`.
        path: String,
        /// The status id.
        status: String,
        /// The fixed message of the failure, which holds no file content.
        error: String,
        /// The code a run reports for the failure, which names its cause.
        code: String,
    },
    /// The lockfile line, with no error message.
    #[code("cli-doctor-line-plugins")]
    #[text("plugins: {path} {status}")]
    LinePlugins {
        /// The lockfile, already redacted by `path_for_log`.
        path: String,
        /// The lockfile status id.
        status: String,
    },
    /// The lockfile line, with an error message.
    #[code("cli-doctor-line-plugins-error")]
    #[text("plugins: {path} {status}: {error}")]
    LinePluginsError {
        /// The lockfile, already redacted by `path_for_log`.
        path: String,
        /// The lockfile status id.
        status: String,
        /// The fixed message of the failure, which holds no file content.
        error: String,
    },
    /// One locked plugin. The report indents it by two spaces under the lockfile line.
    #[code("cli-doctor-line-plugin-item")]
    #[text("{id} {version} ({kind}) {state}")]
    LinePluginItem {
        /// The plugin id.
        id: String,
        /// The locked version.
        version: String,
        /// The kind id: `data` or `code`.
        kind: String,
        /// The state id.
        state: String,
    },
    /// One locked plugin that loads. The report indents it by two spaces under the lockfile
    /// line.
    #[code("cli-doctor-line-plugin-item-loaded")]
    #[text("{id} {version} ({kind}) {state}, loads")]
    LinePluginItemLoaded {
        /// The plugin id.
        id: String,
        /// The locked version.
        version: String,
        /// The kind id: `data` or `code`.
        kind: String,
        /// The state id.
        state: String,
    },
    /// One locked plugin that the load refuses, with the code of the refusal. The report
    /// indents it by two spaces under the lockfile line.
    #[code("cli-doctor-line-plugin-item-refused")]
    #[text("{id} {version} ({kind}) {state}, refused: {code}")]
    LinePluginItemRefused {
        /// The plugin id.
        id: String,
        /// The locked version.
        version: String,
        /// The kind id: `data` or `code`.
        kind: String,
        /// The state id.
        state: String,
        /// The stable code of the refusal.
        code: String,
    },
    /// The remedy of the refused plugin line above it, which the load states for a lock entry
    /// below its provenance floor. The report indents it by four spaces.
    #[code("cli-doctor-line-plugin-item-remedy")]
    #[text("{remedy}")]
    LinePluginItemRemedy {
        /// The sentence of the load that names the remedy.
        remedy: String,
    },
    /// One locked plugin that awaits `plugins trust` for the code plugin `trust`: itself, or a
    /// code plugin it requires. The report indents it by two spaces under the lockfile line.
    #[code("cli-doctor-line-plugin-item-awaiting-trust")]
    #[text("{id} {version} ({kind}) {state}, awaiting trust: run `slopvac plugins trust {trust}`")]
    LinePluginItemAwaitingTrust {
        /// The plugin id.
        id: String,
        /// The locked version.
        version: String,
        /// The kind id: `data` or `code`.
        kind: String,
        /// The state id.
        state: String,
        /// The id of the code plugin that `plugins trust` takes.
        trust: String,
    },
    /// One route of the project config, with its status before any spawn.
    #[code("cli-doctor-line-route")]
    #[text("route: {kind} {hook}: {status}")]
    LineRoute {
        /// The manifest kind of the hook.
        kind: String,
        /// The hook as `<plugin>:<hook>`, escaped for one line.
        hook: String,
        /// The route status name.
        status: String,
    },
    /// One route of the project config that a check refuses with a code no other status names.
    #[code("cli-doctor-line-route-refused")]
    #[text("route: {kind} {hook}: refused: {code}")]
    LineRouteRefused {
        /// The manifest kind of the hook.
        kind: String,
        /// The hook as `<plugin>:<hook>`, escaped for one line.
        hook: String,
        /// The stable code of the refusal.
        code: String,
    },
    /// The trust store line.
    #[code("cli-doctor-line-trust")]
    #[text("trust: {status} ({approvals} plugin approvals, {pins} pinned keys)")]
    LineTrust {
        /// The trust store status id.
        status: String,
        /// The number of recorded plugin approvals.
        #[count]
        approvals: usize,
        /// The number of pinned keys.
        #[count]
        pins: usize,
    },
    /// A directory that does not exist.
    #[code("cli-doctor-dir-absent")]
    #[text("{name} dir: {path} (absent)")]
    DirAbsent {
        /// `cache`, `data` or `state`.
        name: String,
        /// The directory, already redacted by `path_for_log`.
        path: String,
    },
    /// A directory that exists, with no size.
    #[code("cli-doctor-dir-present")]
    #[text("{name} dir: {path} (exists)")]
    DirPresent {
        /// `cache`, `data` or `state`.
        name: String,
        /// The directory, already redacted by `path_for_log`.
        path: String,
    },
    /// A directory that exists, with the size of the regular files in it.
    #[code("cli-doctor-dir-sized")]
    #[text("{name} dir: {path} (exists, {bytes} bytes)")]
    DirSized {
        /// `cache`, `data` or `state`.
        name: String,
        /// The directory, already redacted by `path_for_log`.
        path: String,
        /// The total size in bytes.
        #[count]
        bytes: u64,
    },
    /// A directory that exists, whose size walk stopped at the entry limit.
    #[code("cli-doctor-dir-sized-truncated")]
    #[text("{name} dir: {path} (exists, {bytes} bytes+)")]
    DirSizedTruncated {
        /// `cache`, `data` or `state`.
        name: String,
        /// The directory, already redacted by `path_for_log`.
        path: String,
        /// The size counted before the walk stopped, in bytes.
        #[count]
        bytes: u64,
    },
    /// A reviewer agent file that sets a model.
    #[code("cli-doctor-line-reviewer")]
    #[text("reviewer {harness}: {path} (model {model})")]
    LineReviewer {
        /// The harness name, a fixed value.
        harness: String,
        /// The file, already redacted by `path_for_log`.
        path: String,
        /// The model, checked against the printable model pattern.
        model: String,
    },
    /// A reviewer agent file that sets no model.
    #[code("cli-doctor-line-reviewer-unset")]
    #[text("reviewer {harness}: {path} (no model)")]
    LineReviewerUnset {
        /// The harness name, a fixed value.
        harness: String,
        /// The file, already redacted by `path_for_log`.
        path: String,
    },
    /// A reviewer agent file that sets a model whose value is not a printable model name.
    #[code("cli-doctor-line-reviewer-hidden")]
    #[text("reviewer {harness}: {path} (model not shown)")]
    LineReviewerHidden {
        /// The harness name, a fixed value.
        harness: String,
        /// The file, already redacted by `path_for_log`.
        path: String,
    },
    /// A warning of the report.
    #[code("cli-doctor-line-warning")]
    #[text("warning[{code}]: {message}")]
    LineWarning {
        /// The warning code.
        code: String,
        /// The warning message, which holds no absolute path.
        message: String,
    },
    /// A reviewer agent that sets no model, so the harness picks one.
    #[code("doctor-reviewer-model-unset")]
    #[text("the {harness} reviewer agent {path} sets no model, so the harness picks one")]
    ReviewerModelUnset {
        /// The harness name, a fixed value.
        harness: String,
        /// The file, already redacted by `path_for_log`.
        path: String,
    },
    /// A managed reviewer agent path that doctor cannot read, so its model is not checked.
    #[code("doctor-reviewer-unreadable")]
    #[text(
        "the {harness} reviewer agent {path} cannot be read, so doctor does not check its model"
    )]
    ReviewerUnreadable {
        /// The harness name, a fixed value.
        harness: String,
        /// The file, already redacted by `path_for_log`.
        path: String,
    },
    /// The revocation list cache does not verify or is not a regular file.
    #[code("cli-doctor-revocations-invalid")]
    #[text(
        "the cached revocation list does not verify: run `slopvac plugins sync` online, and see `revocation-cache-invalid` in the error codes if it refuses"
    )]
    RevocationsInvalid,
    /// The revocation line with no list.
    #[code("cli-doctor-line-revocations")]
    #[text("revocations: {status}")]
    LineRevocations {
        /// The status id.
        status: String,
    },
    /// The revocation line of a verified list.
    #[code("cli-doctor-line-revocations-list")]
    #[text("revocations: {status} (issued {issued}, expires {expires}, fetched {fetched})")]
    LineRevocationsList {
        /// The status id.
        status: String,
        /// The signed `issued` time.
        issued: String,
        /// The signed `expires` time.
        expires: String,
        /// The time the list was fetched.
        fetched: String,
    },
    /// The revocation line with an error message.
    #[code("cli-doctor-line-revocations-error")]
    #[text("revocations: {status}: {error}")]
    LineRevocationsError {
        /// The status id.
        status: String,
        /// The fixed message of the failure.
        error: String,
    },
    /// The cached revocation list expires within a week.
    #[code("doctor-revocations-expiring")]
    #[text(
        "the cached revocation list expires in {days} days: run `slopvac plugins sync` online to refresh it"
    )]
    RevocationsExpiring {
        /// Whole days until the signed `expires` time.
        #[count]
        days: u64,
    },
    /// Nothing needs attention.
    #[code("cli-doctor-line-ok")]
    #[text("ok")]
    LineOk,
    /// Something needs attention.
    #[code("cli-doctor-line-problems")]
    #[text("problems found")]
    LineProblems,
}

/// The entries of the doctor text, for the message registry.
#[must_use]
pub fn message_entries() -> &'static [Entry] {
    Doctor::entries()
}
