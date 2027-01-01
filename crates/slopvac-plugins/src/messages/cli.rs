//! Messages of the `slopvac plugins` command group: help text, the lines the commands print and
//! the failures of the group itself.

use std::sync::{Mutex, PoisonError};

use slopvac_messages::{Arg, Catalog, Entry, Kind, Param, ParamKind, Value};
use slopvac_update::messages::UpdateMessage;

use crate::oci::OciError;

/// The notices of `plugins search` about an index it could not read fresh (plugin-index.md,
/// section 9). Each names the index and never its source or text from it.
#[derive(Debug, Clone, PartialEq, Eq, Catalog)]
pub(crate) enum SearchNotice {
    /// The index could not be fetched, read or recorded in its cache.
    #[code("index-fetch-failed")]
    #[notice("index `{name}` could not be fetched, read or recorded in its cache")]
    FetchFailed { name: String },
    /// The default index failed the signature check.
    #[code("index-signature-invalid")]
    #[notice("index `{name}` failed the signature check")]
    SignatureInvalid { name: String },
    /// No verified revocation list in force is at hand, so the default index was not checked.
    #[code("index-revocations-unavailable")]
    #[notice("index `{name}` was not checked: no verified revocation list in force is at hand")]
    RevocationsUnavailable { name: String },
    /// The revocation list in force revokes the plugins key of the default index.
    #[code("index-key-revoked")]
    #[notice("index `{name}` was not checked: the revocation list revokes its plugins key")]
    KeyRevoked { name: String },
    /// The default index is older than the one already accepted.
    #[code("index-rollback")]
    #[notice("index `{name}` is older than the copy already accepted")]
    Rollback { name: String },
}

/// The notices that only the JSON document of `plugins add` carries (plugins.md, section
/// 8.1). The text report prints the listing itself, as `plugins search` shows it.
#[derive(Debug, Clone, PartialEq, Eq, Catalog)]
pub(crate) enum AddNotice {
    /// `add` took the source of a first-party listing that the default index does not list.
    #[code("plugins-add-not-in-default")]
    #[notice(
        "the listing of `{namespace}/{id}` claims the first-party namespace, and the {name} index does not list it"
    )]
    NotInDefault {
        namespace: String,
        id: String,
        name: String,
    },
}

/// Help text of the group, its subcommands and their arguments, and the lines the commands
/// print.
#[derive(Debug, Clone, PartialEq, Eq, Catalog)]
pub(crate) enum CliText {
    /// Help for the `plugins` group.
    #[code("plugins-help-about")]
    #[text("Manage data plugins and code plugins: sync, trust, update.")]
    HelpAbout,
    /// Help for `plugins list`.
    #[code("plugins-help-list")]
    #[text("List the built-in core and each plugin that the config names.")]
    HelpList,
    /// Help for `plugins search`.
    #[code("plugins-help-search")]
    #[text("Search the plugin indexes that the config names.")]
    HelpSearch,
    /// Help for `plugins add`.
    #[code("plugins-help-add")]
    #[text(
        "Add a plugin to the project config, lock its version and install it: the newest allowed version of an oci:// source, or the version in the manifest of any other source. Without --source, the source comes from the one listing of the id in the configured indexes."
    )]
    HelpAdd,
    /// Help for the `--source` option of `add`.
    #[code("plugins-help-arg-source")]
    #[text(
        "The plugin's source: an oci:// repository, a path in the project, an https:// archive or a git+https:// URL pinned to a commit."
    )]
    ArgSource,
    /// Help for the `--namespace` option of `add`.
    #[code("plugins-help-arg-add-namespace")]
    #[text("Read the listing in this namespace, when the indexes list the id in several.")]
    ArgAddNamespace,
    /// Help for the `--version` option of `add`.
    #[code("plugins-help-arg-version")]
    #[text(
        "The version requirement of the entry, such as `^1.2`. Without it, add locks version X.Y.Z and writes `^X.Y.Z`: the newest stable version of an `oci://` source, or the version in the manifest of any other source."
    )]
    ArgVersion,
    /// Help for `plugins sync`.
    #[code("plugins-help-sync")]
    #[text(
        "Install what the lock pins and verify the digest of each entry that has one. A project directory is used in place: it has no digest, and sync ignores one that an earlier lock holds."
    )]
    HelpSync,
    /// Help for `plugins status`.
    #[code("plugins-help-status")]
    #[text("Show each locked plugin with its kind, install state and trust state.")]
    HelpStatus,
    /// Help for `plugins outdated`.
    #[code("plugins-help-outdated")]
    #[text("List later versions from the pinned sources.")]
    HelpOutdated,
    /// Help for `plugins update`.
    #[code("plugins-help-update")]
    #[text(
        "Move the lock to the newest versions that the config allows. Before it writes the lock, print how the declaration of each code plugin that moves differs from its latest trusted record. Exit 2 with `plugins-store-failed` when the trust store cannot be read while comparing declarations."
    )]
    HelpUpdate,
    /// Help for `plugins trust`.
    #[code("plugins-help-trust")]
    #[text(
        "Record trust for an installed plugin, after checking it against the lock and its provenance: the trust hash of a code plugin, or, for a data plugin, the content hash that the lock pins or the location of the project directory it reads in place. Refuse an entry below its provenance floor with `lock-provenance-downgrade` unless `--allow-provenance-downgrade` is passed. Exit 2 and record no trust when the plugin, the lock or a check is not valid."
    )]
    HelpTrust,
    /// Help for `plugins untrust`.
    #[code("plugins-help-untrust")]
    #[text("Remove the trust recorded for a code plugin or a data plugin.")]
    HelpUntrust,
    /// Help for `plugins pin`.
    #[code("plugins-help-pin")]
    #[text("Pin a publisher key for one namespace on one registry host.")]
    HelpPin,
    /// Help for `plugins rotate`.
    #[code("plugins-help-rotate")]
    #[text("Accept a key rotation for a pinned namespace and replace the pin.")]
    HelpRotate,
    /// Help for `plugins new`.
    #[code("plugins-help-new")]
    #[text("Create the files of a new plugin.")]
    HelpNew,
    /// Help for `plugins validate`.
    #[code("plugins-help-validate")]
    #[text(
        "Check a plugin's files against their schemas. A config it provides is checked on its own: a config it extends and a style it lists are not resolved."
    )]
    HelpValidate,
    /// Help for `plugins test`.
    #[code("plugins-help-test")]
    #[text("Run the test cases and examples of a plugin's rules.")]
    HelpTest,
    /// Help for `plugins build`.
    #[code("plugins-help-build")]
    #[text("Build the artifact of a plugin.")]
    HelpBuild,
    /// Help for `plugins publish`.
    #[code("plugins-help-publish")]
    #[text(
        "Push the artifact that plugins build wrote, with its minisign signature, and tag it with its version. The trust store must pin the signing key for the registry and namespace."
    )]
    HelpPublish,
    /// Help for the search query argument.
    #[code("plugins-help-arg-query")]
    #[text("Words to look for in plugin ids and descriptions.")]
    ArgQuery,
    /// Help for the `--index` option.
    #[code("plugins-help-arg-index")]
    #[text("Search only the configured index with this name.")]
    ArgIndex,
    /// Help for a plugin id argument.
    #[code("plugins-help-arg-id")]
    #[text("The plugin id.")]
    ArgId,
    /// Help for the optional plugin ids of `update`.
    #[code("plugins-help-arg-ids")]
    #[text("Update only these plugins. Default: every locked plugin.")]
    ArgIds,
    /// Help for the `--allow-provenance-downgrade` flag of `sync`, `trust` and `update`.
    #[code("plugins-help-arg-allow-provenance-downgrade")]
    #[text(
        "Skip the provenance floor check. A lock entry is then accepted when its source kind, registry or namespace differs from the one locked with a verified signature. `update` also accepts an entry that records no signature. `sync` and `trust` still refuse an unsigned OCI entry and verify its signature."
    )]
    ArgAllowProvenanceDowngrade,
    /// Help for a namespace argument.
    #[code("plugins-help-arg-namespace")]
    #[text("The publisher namespace.")]
    ArgNamespace,
    /// Help for the fingerprint argument of `pin`.
    #[code("plugins-help-arg-fingerprint")]
    #[text("The key fingerprint: 64 lowercase hex digits.")]
    ArgFingerprint,
    /// Help for the `--registry` option.
    #[code("plugins-help-arg-registry")]
    #[text("The registry host.")]
    ArgRegistry,
    /// Help for the `--key` option of `pin`.
    #[code("plugins-help-arg-key")]
    #[text(
        "The publisher's minisign.pub file, or a file with only its base64 line. At most 4 KiB."
    )]
    ArgKey,
    /// Help for the fingerprint argument of `rotate`.
    #[code("plugins-help-arg-new-fingerprint")]
    #[text("The fingerprint of the new key: 64 lowercase hex digits.")]
    ArgNewFingerprint,
    /// Help for the `--statement` option of `rotate`.
    #[code("plugins-help-arg-statement")]
    #[text("The rotation statement file. At most 4 KiB.")]
    ArgStatement,
    /// Help for the `--old-signature` option of `rotate`.
    #[code("plugins-help-arg-old-signature")]
    #[text("The signature of the statement by the pinned key. At most 4 KiB.")]
    ArgOldSignature,
    /// Help for the `--new-signature` option of `rotate`.
    #[code("plugins-help-arg-new-signature")]
    #[text("The signature of the statement by the new key. At most 4 KiB.")]
    ArgNewSignature,
    /// A namespace argument that is not a namespace.
    #[code("plugins-arg-bad-namespace")]
    #[text(
        "a namespace is a lowercase letter followed by up to 63 lowercase letters, digits or hyphens"
    )]
    BadNamespace,
    /// A fingerprint argument that is not 64 lowercase hex digits.
    #[code("plugins-arg-bad-fingerprint")]
    #[text("a fingerprint is 64 lowercase hex digits")]
    BadFingerprint,
    /// A `--registry` value that is not a registry host.
    #[code("plugins-arg-bad-registry")]
    #[text("a registry is a host name with an optional port, such as ghcr.io")]
    BadRegistry,
    /// Help for the name argument of `new`.
    #[code("plugins-help-arg-name")]
    #[text("The id of the new plugin.")]
    ArgName,
    /// Help for the `--kind` option of `new`.
    #[code("plugins-help-arg-kind")]
    #[text("The kind of the new plugin. This command creates data plugins only.")]
    ArgKind,
    /// Help for the `--dir` option of `new`.
    #[code("plugins-help-arg-dir")]
    #[text("The directory to create the plugin in. Default: a directory named after the id.")]
    ArgDir,
    /// Help for the `--to` option of `build`.
    #[code("plugins-help-arg-to")]
    #[text("The repository the artifact is for. Its namespace goes into the signed statement.")]
    ArgTo,
    /// Help for the `--key-id` option of `build`.
    #[code("plugins-help-arg-key-id")]
    #[text("The minisign key id that signs the statement: 16 hex digits.")]
    ArgKeyId,
    /// Help for the `--signature` option of `publish`.
    #[code("plugins-help-arg-signature")]
    #[text("The minisign signature of the statement that plugins build wrote.")]
    ArgSignature,
    /// Help for the `--to` option of `publish`.
    #[code("plugins-help-arg-publish-to")]
    #[text("The repository to publish to: the one that plugins build was given.")]
    ArgPublishTo,
    /// Help for the plugin directory argument.
    #[code("plugins-help-arg-path")]
    #[text("The plugin directory. Default: the current directory.")]
    ArgPath,
    /// One plugin in `status` or `list`: its id, version, kind and the parts that describe it.
    #[code("plugins-line")]
    #[text("{id} {version} ({kind}): {parts}")]
    Line {
        id: String,
        version: String,
        kind: String,
        parts: String,
    },
    /// The plugin's tree is installed and intact.
    #[code("plugins-part-installed")]
    #[text("installed")]
    PartInstalled,
    /// The plugin's tree is not installed.
    #[code("plugins-part-not-installed")]
    #[text("not installed; run `slopvac plugins sync`")]
    PartNotInstalled,
    /// The installed tree differs from the lock.
    #[code("plugins-part-changed")]
    #[text("changed since it was locked; run `slopvac plugins sync`")]
    PartChanged,
    /// The revocation list names the plugin's digest or signing key.
    #[code("plugins-part-revoked")]
    #[text("revoked")]
    PartRevoked,
    /// The plugin's content hash has a trust record.
    #[code("plugins-part-trusted")]
    #[text("trusted")]
    PartTrusted,
    /// The plugin's content hash is named in `SLOPVAC_TRUST`.
    #[code("plugins-part-trusted-env")]
    #[text("trusted by SLOPVAC_TRUST")]
    PartTrustedEnv,
    /// The revocation list names the code plugin's content hash.
    #[code("plugins-part-trust-revoked")]
    #[text("trust revoked")]
    PartTrustRevoked,
    /// The plugin has no trust record.
    #[code("plugins-part-untrusted")]
    #[text("not trusted; run `slopvac plugins trust {id}`")]
    PartUntrusted { id: String },
    /// The trust state could not be worked out.
    #[code("plugins-part-trust-unknown")]
    #[text("trust state unknown: {why}")]
    PartTrustUnknown { why: String },
    /// The load of a code plugin read another kind of tree than the status inspected: a
    /// directory in place where it inspected an archive, or the reverse. Also given when the path
    /// no longer names the tree the status inspected before the line was complete: another
    /// directory, or a directory where it inspected an archive.
    #[code("plugins-part-source-changed")]
    #[text(
        "trust state unknown: the source changed while status read it; run `slopvac plugins status` again"
    )]
    PartSourceChanged,
    /// The managed Python environment passes its full check.
    #[code("plugins-part-python-verified")]
    #[text("python environment verified")]
    PartPythonVerified,
    /// The managed Python environment is not built.
    #[code("plugins-part-python-missing")]
    #[text("python environment missing; run `slopvac plugins sync`")]
    PartPythonMissing,
    /// The managed Python environment fails its check.
    #[code("plugins-part-python-failed")]
    #[text("python environment failed: {why}")]
    PartPythonFailed { why: String },
    /// The built-in core in `list`.
    #[code("plugins-list-core")]
    #[text("core {version}: built in")]
    ListCore { version: String },
    /// The compat styles of the core in `list`.
    #[code("plugins-list-core-compat")]
    #[text("core compat styles: {styles}")]
    ListCoreCompat { styles: String },
    /// A plugin that the config names and the lock does not.
    #[code("plugins-list-not-locked")]
    #[text(
        "{id}: named in the config, not locked; save its entry, remove it, run `slopvac plugins add {id}` with its `--source` and `--version`, and restore any root `env` list"
    )]
    ListNotLocked { id: String },
    /// One plugin that `sync` handled.
    #[code("plugins-sync-line")]
    #[text("{id} {version}: {change}")]
    SyncLine {
        id: String,
        version: String,
        change: String,
    },
    /// Sync removed a cached file of the plugin that was not what it must be and fetched it
    /// again.
    #[code("plugins-sync-repaired")]
    #[text("{id}: a cached file was not what it should be; it was removed and fetched again")]
    SyncRepaired { id: String },
    /// A data plugin that sync installed whose content hash has no trust record, so `lint`
    /// refuses it until the user trusts it.
    #[code("plugins-sync-untrusted")]
    #[text("{id}: not trusted, so `slopvac lint` refuses it; run `slopvac plugins trust {id}`")]
    SyncUntrusted { id: String },
    /// A lock entry for a project directory that still holds a content digest from an earlier
    /// lock. The lock pins the path alone now, so sync ignores the digest.
    #[code("plugins-sync-path-digest-ignored")]
    #[text(
        "plugin {id}: the lock holds a content digest for a path source, which is ignored: the lock pins the path alone, and a code plugin needs `slopvac plugins trust` again after a change"
    )]
    SyncPathDigestIgnored { id: String },
    /// A code plugin whose cached files cannot be read, as the loader refuses it.
    #[code("plugins-load-store-unreadable")]
    #[text("cannot read the cached files of plugin `{id}`")]
    LoadStoreUnreadable { id: String },
    /// A code plugin that the loader does not load, because its installed manifest differs
    /// from its lock entry in `field`.
    #[code("plugins-load-manifest-mismatch")]
    #[text("plugin `{id}`: the installed manifest has another {field} than the lock")]
    LoadManifestMismatch { id: String, field: String },
    /// Sync extracted the plugin for the first time.
    #[code("plugins-change-installed")]
    #[text("installed")]
    ChangeInstalled,
    /// Sync found the plugin installed.
    #[code("plugins-change-unchanged")]
    #[text("unchanged")]
    ChangeUnchanged,
    /// Sync replaced a modified tree.
    #[code("plugins-change-reinstalled")]
    #[text("reinstalled")]
    ChangeReinstalled,
    /// Sync used a project directory in place.
    #[code("plugins-change-in-place")]
    #[text("in place")]
    ChangeInPlace,
    /// A notice that does not fail the run.
    #[code("plugins-notice-line")]
    #[text("notice[{code}]: {message}")]
    NoticeLine { code: String, message: String },
    /// The indexes that list a search result.
    #[code("plugins-search-listed-by")]
    #[text("listed by {names}")]
    SearchListedBy { names: String },
    /// An index whose results come from its cache, in the `listed by` line.
    #[code("plugins-search-cached-name")]
    #[text("{name} (cached {time})")]
    SearchCachedName { name: String, time: String },
    /// A result that shares its namespace and id with another listing.
    #[code("plugins-search-conflicting")]
    #[text(
        "conflicting listings: another result lists `{namespace}/{id}` with another source or key"
    )]
    SearchConflicting { namespace: String, id: String },
    /// A first-party result that the default index does not list.
    #[code("plugins-search-not-in-default")]
    #[text("not in the {name} index")]
    SearchNotInDefault { name: String },
    /// An index with no cache, in offline mode.
    #[code("plugins-search-offline-index")]
    #[text("index `{name}` has no cache, and offline mode opens no connection")]
    SearchOfflineIndex { name: String },
    /// `update` moved a plugin to a newer version.
    #[code("plugins-update-updated")]
    #[text("{id}: updated {from} to {to}")]
    UpdateUpdated {
        id: String,
        from: String,
        to: String,
    },
    /// `update` moved a plugin to a version that targets another extension API.
    #[code("plugins-cli-update-api-changed")]
    #[text("plugin `{id}`: extension API {from} → {to}")]
    UpdateApiChanged {
        id: String,
        #[count]
        from: u64,
        #[count]
        to: u64,
    },
    /// `update` moved a plugin to a version that requires more plugins and drops none. The
    /// list writes each id in backticks, joined with `, `, for example `` `b`, `c` ``.
    #[code("plugins-cli-update-requires-added")]
    #[text("plugin `{id}`: adds {added} to its requirements")]
    UpdateRequiresAdded { id: String, added: String },
    /// `update` moved a plugin to a version that drops required plugins and adds none. The
    /// list writes each id in backticks, joined with `, `, for example `` `b`, `c` ``.
    #[code("plugins-cli-update-requires-dropped")]
    #[text("plugin `{id}`: drops {removed} from its requirements")]
    UpdateRequiresDropped { id: String, removed: String },
    /// `update` moved a plugin to a version that both adds and drops required plugins. Each
    /// list writes each id in backticks, joined with `, `, for example `` `b`, `c` ``.
    #[code("plugins-cli-update-requires-changed")]
    #[text("plugin `{id}`: adds {added} to its requirements and drops {removed}")]
    UpdateRequiresChanged {
        id: String,
        added: String,
        removed: String,
    },
    /// `update` moves a code plugin to a version whose declaration differs from the one
    /// the user trusted. `change` is one difference line of the trust gate, such as
    /// `network: false -> true` or `hook added: tagger/main`. Update prints these before it
    /// writes the lock.
    #[code("plugins-cli-update-declaration-changed")]
    #[text("plugin `{id}` {version}: {change}")]
    UpdateDeclarationChanged {
        id: String,
        version: String,
        change: String,
    },
    /// `update` found nothing newer in range.
    #[code("plugins-update-unchanged")]
    #[text("{id}: unchanged at {version}")]
    UpdateUnchanged { id: String, version: String },
    /// `update` found a newer version and refused it, for a cause whose text names a path. It
    /// shows the stable code alone.
    #[code("plugins-update-refused")]
    #[text("{id}: refused: {code}")]
    UpdateRefused { id: String, code: String },
    /// `update` found a newer version and refused it, for a cause whose text names no path. It
    /// shows the stable code and the text of the refusal.
    #[code("plugins-update-refused-detail")]
    #[text("{id}: refused: {code}: {detail}")]
    UpdateRefusedDetail {
        id: String,
        code: String,
        detail: String,
    },
    /// A newer version exists outside the configured range.
    #[code("plugins-update-outside-range")]
    #[text("{id}: {version} is newer than the range allows")]
    UpdateOutsideRange { id: String, version: String },
    /// A plugin that `outdated` could not check.
    #[code("plugins-outdated-failed")]
    #[text("{id}: cannot check for newer versions: {reason}")]
    OutdatedFailed { id: String, reason: String },
    /// A plugin id in the config that is not a valid id. It names the entry, never the value.
    #[code("plugins-config-id-invalid")]
    #[text("the plugin entry {position} in the config has an id that is not a valid plugin id")]
    ConfigIdInvalid { position: usize },
    /// A version range in the config that does not parse. It names the plugin, never the value.
    #[code("plugins-config-range-invalid")]
    #[text("the version range of plugin `{id}` in the config is not a valid range")]
    ConfigRangeInvalid { id: String },
    /// A source in the config that is not a valid plugin source. It names the plugin, never
    /// the value, which can carry a credential.
    #[code("plugins-config-source-invalid")]
    #[text("the source of plugin `{id}` in the config is not a valid plugin source")]
    ConfigSourceInvalid { id: String },
    /// `add` named an id that is not a valid plugin id. It never repeats the value.
    #[code("plugins-add-id-invalid")]
    #[text(
        "the plugin id is not valid: it starts with a lowercase letter, then lowercase letters, digits and hyphens"
    )]
    AddIdInvalid,
    /// `add` named the reserved id `core`.
    #[code("plugins-add-id-reserved")]
    #[text("`core` is reserved for the built-in plugin and cannot be added")]
    AddIdReserved,
    /// `add` named an id that the config already lists.
    #[code("plugins-add-id-repeated")]
    #[text("`{id}` is already in the config; each plugin id appears once")]
    AddIdRepeated { id: String },
    /// `add` got a source that is not a valid plugin source. It never repeats the value, which
    /// can carry a credential.
    #[code("plugins-add-source-invalid")]
    #[text("the source of plugin `{id}` is not a valid plugin source")]
    AddSourceInvalid { id: String },
    /// No selected index lists the id that `add` got without a source.
    #[code("plugins-add-not-listed-id")]
    #[text("no selected index lists plugin `{id}`")]
    AddNotListed { id: String },
    /// The selected indexes list the id, but not in the namespace that `add` got.
    #[code("plugins-add-not-listed-namespace")]
    #[text(
        "no selected index lists plugin `{id}` in the namespace `{namespace}`; they list it in the namespaces {namespaces}"
    )]
    AddNotListedInNamespace {
        id: String,
        namespace: String,
        namespaces: String,
    },
    /// `add` got a version requirement that does not parse.
    #[code("plugins-add-range-invalid")]
    #[text("the version requirement of plugin `{id}` is not a valid range")]
    AddRangeInvalid { id: String },
    /// The `plugins` key of the project config is not a list that `add` can extend.
    #[code("plugins-add-not-a-list")]
    #[text("`plugins` in `{file}` is not a list of plugin entries")]
    AddNotAList { file: String },
    /// `add` wrote the entry and locked the version it resolved.
    #[code("plugins-add-added")]
    #[text("{id}: added to `{file}` with the version requirement `{req}`, locked at {version}")]
    AddAdded {
        id: String,
        file: String,
        req: String,
        version: String,
    },
    /// `add` installed a code plugin, which loads only once it is trusted.
    #[code("plugins-add-trust-needed")]
    #[notice("{id}: a code plugin loads only once trusted; run `slopvac plugins trust {id}`")]
    AddTrustNeeded { id: String },
    /// A lock file that does not parse, with no location.
    #[code("plugins-lock-diagnostic-whole")]
    #[text("not a valid lockfile")]
    LockDiagnosticWhole,
    /// Where a lock file is wrong. The segments are known keys or indexes.
    #[code("plugins-lock-diagnostic-at")]
    #[text("invalid value at {pointer}")]
    LockDiagnosticAt { pointer: String },
    /// Trust was recorded for a code plugin.
    #[code("plugins-trusted")]
    #[text("trusted `{id}` with content hash {hash}")]
    Trusted { id: String, hash: String },
    /// The value that `SLOPVAC_TRUST` takes for a data plugin read in place from a project
    /// directory, which is not the hash that the trust store records for it.
    #[code("plugins-env-hash")]
    #[text("SLOPVAC_TRUST hash: {hash}")]
    EnvHash { hash: String },
    /// Where the trusted bytes of a signed plugin came from.
    #[code("plugins-trusted-signed")]
    #[text("source: {kind} {origin}; signed by {key_id}")]
    TrustedSigned {
        kind: String,
        origin: String,
        key_id: String,
    },
    /// Where the trusted bytes of an unsigned plugin came from.
    #[code("plugins-trusted-unsigned")]
    #[text("source: {kind} {origin}; unsigned")]
    TrustedUnsigned { kind: String, origin: String },
    /// Residual risk R1, said at each `trust`.
    #[code("plugins-trust-not-containment")]
    #[text(
        "Trust is not containment: a trusted plugin runs with your rights, and slopvac has no sandbox."
    )]
    TrustNotContainment,
    /// No loader was given for the plugin files.
    #[code("plugins-why-no-loader")]
    #[text("the plugin files are not loaded")]
    WhyNoLoader,
    /// A project directory read in place does not load; `plugins validate` of its path, run
    /// from the project root, names the file and the rule it breaks.
    #[code("plugins-why-in-place-refused")]
    #[text(
        "the plugin does not load; run `slopvac plugins validate -- {path}` from the project \
         root to see why"
    )]
    WhyInPlaceRefused {
        /// The path source of the lock entry, relative to the project root, escaped for a
        /// terminal and then quoted as one word of a POSIX shell.
        path: String,
    },
    /// A data plugin's installed tree is missing or does not match the lock.
    #[code("plugins-why-not-installed")]
    #[text(
        "the installed plugin is missing or does not match the lock; run `slopvac plugins sync`"
    )]
    WhyNotInstalled,
    /// No store of managed Python environments was given.
    #[code("plugins-why-no-envs")]
    #[text("the managed Python environments are not available")]
    WhyNoEnvs,
    /// A reason that carries the code of its failure.
    #[code("plugins-why-coded")]
    #[text("{code}: {detail}")]
    WhyCoded { code: String, detail: String },
    /// A publisher key was pinned.
    #[code("plugins-pinned")]
    #[text("pinned key {fingerprint} for namespace `{namespace}` on {registry}")]
    Pinned {
        fingerprint: String,
        namespace: String,
        registry: String,
    },
    /// A key rotation replaced a pin.
    #[code("plugins-rotated")]
    #[text("rotated the key for namespace `{namespace}` on {registry} from {old} to {new}")]
    Rotated {
        namespace: String,
        registry: String,
        old: String,
        new: String,
    },
    /// Trust for a plugin was removed.
    #[code("plugins-untrusted")]
    #[text("removed the trust recorded for `{id}`")]
    Untrusted { id: String },
    /// The path of a `plugins` subcommand after `slopvac`, for the not-available refusal.
    #[code("plugins-command-path")]
    #[text("plugins {name}")]
    CommandPath { name: String },
}

/// Why a `slopvac plugins` command stopped. Each one exits 2.
///
/// The variants that wrap a library failure keep it as their `source`. A trust store failure
/// is kept as redacted text, because the store's own error names an absolute path.
#[derive(Debug, Catalog)]
#[non_exhaustive]
pub enum RunError {
    /// The subcommand exists in the command tree but has no implementation in this build.
    #[code("command-not-wired")]
    #[message("`slopvac {command}` is not available in this build yet.")]
    NotWired {
        /// The command after `slopvac`, as the user typed it, such as `plugins search`.
        command: String,
    },
    /// The lock file could not be read.
    #[code("plugins-lock-unreadable")]
    #[message("cannot read the lock file: {detail}")]
    LockUnreadable {
        /// What went wrong.
        detail: String,
        /// The read failure, which names no path outside the root.
        #[source]
        source: slopvac_fs::Error,
    },
    /// The lock file is not a valid lock.
    #[code("plugins-lock-invalid")]
    #[message("{detail}")]
    LockInvalid {
        /// The sentence of the failure.
        detail: String,
        /// The same sentence as a cause: the location only, never the text of the lock.
        #[source]
        source: Redacted,
    },
    /// A sync, update, revocation or trust store operation failed. The code and the message are
    /// those of the failure, with every path shown under the project root.
    #[code(delegate)]
    Failed {
        /// The failure as redacted text with its own code.
        #[from]
        source: Reported,
    },
    /// A registry could not be listed.
    #[code("plugins-fetch-failed")]
    #[message("{detail}")]
    Fetch {
        /// The sentence of the failure.
        detail: String,
        /// The registry failure.
        #[source]
        source: Box<OciError>,
    },
    /// The trust store or the provenance record failed. The
    /// cause is redacted text: the store's own error names the absolute path of the file.
    #[code("plugins-store-failed")]
    #[message("{detail}")]
    Store {
        /// The sentence of the failure, with paths shown under the project root.
        detail: String,
        /// The same sentence as a cause, with no further chain.
        #[source]
        source: Redacted,
    },
    /// The group could not be set up: the per-user directory or the index cache cannot be
    /// resolved, or the key policy cannot be built. The message names a variable or a role and
    /// shows no value or path.
    #[code("plugins-setup-failed")]
    #[message("{detail}")]
    Setup {
        /// The sentence of the failure.
        detail: String,
        /// The same sentence as a cause, with no further chain.
        #[source]
        source: Redacted,
    },
    /// A command that needs the network ran in offline mode.
    #[code(delegate)]
    Offline {
        /// The shared `offline-network-needed` message.
        #[from]
        source: UpdateMessage,
    },
    /// `plugins search --index` named an index that the config does not define.
    #[code("index-unknown")]
    #[message("no configured index is named `{name}`")]
    IndexUnknown {
        /// The name, escaped for the terminal.
        name: String,
    },
    /// The id names no plugin in the lock.
    #[code("plugins-unknown-plugin")]
    #[message("`{id}` is not in the lock")]
    UnknownPlugin {
        /// The plugin id.
        id: String,
    },
    /// A command that would start a plugin process, such as `setup <plugin>:<harness>`,
    /// `review` or `trust`, named a data plugin, which runs no code.
    #[code("plugin-not-code")]
    #[message("`{id}` is a data plugin; it runs no code, so it has no process to start")]
    NotCode {
        /// The plugin id.
        id: String,
    },
    /// `untrust` named a plugin that has no trust record.
    #[code("plugins-untrust-not-trusted")]
    #[message("no trust is recorded for `{id}`")]
    NotTrusted {
        /// The plugin id.
        id: String,
    },
    /// The revocation list names the plugin, so trust is refused.
    #[code("plugins-trust-revoked-plugin")]
    #[message("`{id}` is on the revocation list; trust is refused")]
    Revoked {
        /// The plugin id.
        id: String,
    },
    /// The files of a plugin could not be loaded for trust.
    #[code("plugins-trust-inputs-failed")]
    #[message("cannot load `{id}` to record trust: {detail}")]
    TrustInputs {
        /// The plugin id.
        id: String,
        /// What went wrong.
        detail: String,
    },
    /// A lock entry drops the signature or changes the source of an id that was locked with a
    /// verified signature.
    #[code("lock-provenance-downgrade")]
    #[message("{detail}")]
    ProvenanceDowngrade {
        /// The sentence of the refusal, which names the plugin and the change.
        detail: String,
    },
    /// `add` found no `slopvac.toml` for the project.
    #[code("plugins-add-no-config")]
    #[message("no `slopvac.toml` holds this project's config; run `slopvac init` first")]
    AddNoConfig,
    /// `add` got a path that leads outside the project root, or a directory that holds the
    /// config file or the lock, which no lock entry can hold.
    #[code("plugins-add-source-unsupported")]
    #[message(
        "the path source of plugin `{id}` leads outside the project root or holds the config file or the lock, and a lock entry holds only a path inside the root that holds neither"
    )]
    AddSourceUnsupported {
        /// The plugin id.
        id: String,
    },
    /// `add` got no source, and no selected index lists the id, in the namespace when it got
    /// one.
    #[code("plugins-add-not-listed")]
    #[message("{detail}")]
    AddNotListed {
        /// The sentence of the refusal, which names the id and any namespaces.
        detail: String,
    },
    /// `add` got no source and no namespace, and the indexes list the id in several namespaces.
    #[code("plugins-add-namespace-ambiguous")]
    #[message(
        "the indexes list plugin `{id}` in the namespaces {namespaces}; pick one with `--namespace`"
    )]
    AddNamespaceAmbiguous {
        /// The plugin id.
        id: String,
        /// The namespaces, each escaped and quoted.
        namespaces: String,
    },
    /// `add` got no source, and the indexes list the id in its namespace with different sources
    /// or keys. The listings are result lines; the message repeats no source.
    #[code("plugins-add-listing-conflict")]
    #[message(
        "the indexes list `{namespace}/{id}` with different sources or keys; pick one with `--index` or `--source`"
    )]
    AddListingConflict {
        /// The namespace, escaped.
        namespace: String,
        /// The plugin id.
        id: String,
    },
    /// `add` got no source, and a selected index could not be read fresh, so a listing of the
    /// id could be missing.
    #[code("plugins-add-index-incomplete")]
    #[message(
        "not every selected index could be read, so a listing of `{id}` could be missing; the notices name the indexes"
    )]
    AddIndexIncomplete {
        /// The plugin id.
        id: String,
    },
    /// No version at the source is one that the requirement allows: no tag of an `oci://`
    /// repository, or not the version that the manifest of another source declares.
    #[code("plugins-add-no-version")]
    #[message("no version of plugin `{id}` at its source matches the version requirement")]
    AddNoVersion {
        /// The plugin id.
        id: String,
    },
    /// The `plugins` list of the project comes from a file that the project config extends, so
    /// an entry in the project config would replace the whole list.
    #[code("plugins-add-inherited")]
    #[message(
        "the `plugins` list comes from `{file}`, which `{project}` extends; add the entry there, or copy the list into `{project}`"
    )]
    AddInherited {
        /// The extended file that declares the list, as provenance shows it.
        file: String,
        /// The project config, as provenance shows it.
        project: String,
    },
    /// The project config could not be read or written.
    #[code("plugins-config-write-failed")]
    #[message("cannot update `{file}`: {detail}")]
    ConfigWrite {
        /// The config file, relative to the project root.
        file: String,
        /// What went wrong, as the kind of the failure.
        detail: String,
    },
    /// Writing the output failed.
    #[code("plugins-output-failed")]
    #[message("cannot write the output: {detail}")]
    Output {
        /// What went wrong.
        detail: String,
        /// The failure, reduced to its kind: the text carries no path.
        #[source]
        source: std::io::Error,
    },
}

/// A sentence kept as a cause, with no chain behind it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Redacted {
    text: String,
}

impl Redacted {
    pub(crate) fn new(text: String) -> Self {
        Self { text }
    }
}

impl std::fmt::Display for Redacted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

impl std::error::Error for Redacted {}

/// A failure of a library operation, kept as its redacted sentence and the code of that
/// failure. It is a catalog of its own, so a lookup through [`Catalog`] by a generic caller or
/// a trait object reports the code of the failure and not a wrapper's.
///
/// Its entry renders the sentence as `{detail}`. The entries are not in the published catalog: each code
/// is already published by the catalog of the failure it stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reported {
    entry: &'static Entry,
    text: String,
}

impl Reported {
    pub(crate) fn new(code: &'static str, text: String) -> Self {
        Self {
            entry: entry_for(code),
            text,
        }
    }
}

/// The entry that renders the sentence under `code`, built once per distinct code. A code is
/// always a `&'static str`, so the set is bounded by the codes that the sources name, and a code
/// that the caller passes comes back unchanged, whichever catalog publishes it.
fn entry_for(code: &'static str) -> &'static Entry {
    static TABLE: Mutex<Vec<&'static Entry>> = Mutex::new(Vec::new());
    const PARAMS: &[Param] = &[Param::new("detail", ParamKind::Text)];
    let mut table = TABLE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(entry) = table.iter().find(|entry| entry.code == code) {
        return entry;
    }
    let entry: &'static Entry = Box::leak(Box::new(Entry::new(
        code,
        Kind::Error,
        "RunError::Failed",
        "{detail}",
        PARAMS,
        "A failed library operation, reported with the code of the failure.",
    )));
    table.push(entry);
    entry
}

impl Catalog for Reported {
    fn entries() -> &'static [Entry] {
        &[]
    }

    fn entry(&self) -> &'static Entry {
        self.entry
    }

    fn args(&self) -> Vec<Arg> {
        vec![Arg::new("detail", Value::Text(self.text.clone()))]
    }
}

impl std::fmt::Display for Reported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

impl std::error::Error for Reported {}

/// The entries of the group's catalogs.
pub(super) fn entries() -> Vec<Entry> {
    [
        CliText::entries(),
        SearchNotice::entries(),
        AddNotice::entries(),
        RunError::entries(),
        &crate::cause::entries(),
    ]
    .concat()
}

#[cfg(test)]
mod reported_tests {
    use super::*;

    #[test]
    fn a_reported_failure_keeps_each_code_it_is_given() {
        for entry in super::super::message_entries() {
            let reported = Reported::new(entry.code, "text".to_owned());
            assert_eq!(Catalog::code(&reported), entry.code);
        }
        let stray = Reported::new("not-a-published-code", "text".to_owned());
        assert_eq!(Catalog::code(&stray), "not-a-published-code");
        assert_eq!(stray.to_string(), "text");
    }

    #[test]
    fn a_reported_failure_keeps_each_code_the_host_maps_from_a_plugin() {
        let rpc = crate::error_codes::RPC_CODES
            .iter()
            .filter(|row| row.host_maps)
            .map(|row| row.name);
        let host = crate::error_codes::HOST_CODES.iter().map(|row| row.name);
        for code in rpc.chain(host) {
            assert_eq!(Catalog::code(&Reported::new(code, "t".to_owned())), code);
        }
    }
}
