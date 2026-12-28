//! The machine output of the `plugins` commands that reach a registry: the one JSON document that
//! `--format json` prints in place of the text report (plugins.md, section 8.1). Its schema is
//! `schemas/v3/plugins-output.schema.json`, which `slopvac-schemas` generates from these types.

use schemars::JsonSchema;
use serde::Serialize;
use slopvac_model::{
    KebabName, NonEmptyString, Notice, NoticeLevel, NoticeMessage, SchemaVersion, absent_not_null,
    x_extensions,
};

/// The document that `slopvac plugins list`, `sync`, `add`, `update`, `outdated`, `search` and
/// `publish` print with `--format json` or `--json`. It holds what the text report prints, and the notices
/// that the text report prints as `notice[<code>]: <message>` lines. A run that completes has
/// `result`; a run that stops has
/// `error` and no `result`. Both carry the notices raised so far. Exactly one of `result` and
/// `error` is present, and `result` has the shape of `command`. The exit code is that of the
/// text report. Unknown keys are errors, and keys that start with `x-` are ignored. Semantics
/// are specified in docs/contract/plugins.md, section 8.1.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(
    transform = x_extensions,
    // A new command adds a branch to `oneOf`, so the root is extensible (schema_compat.py).
    extend("x-slopvac-extensible" = true),
    extend("oneOf" = [
        {"required": ["error"], "not": {"required": ["result"]}},
        {
            "required": ["result"],
            "not": {"required": ["error"]},
            "properties": {"command": {"const": "sync"}, "result": {"$ref": "#/$defs/SyncResult"}}
        },
        {
            "required": ["result"],
            "not": {"required": ["error"]},
            "properties": {"command": {"const": "add"}, "result": {"$ref": "#/$defs/AddResult"}}
        },
        {
            "required": ["result"],
            "not": {"required": ["error"]},
            "properties": {"command": {"const": "update"}, "result": {"$ref": "#/$defs/UpdateResult"}}
        },
        {
            "required": ["result"],
            "not": {"required": ["error"]},
            "properties": {"command": {"const": "outdated"}, "result": {"$ref": "#/$defs/OutdatedResult"}}
        },
        {
            "required": ["result"],
            "not": {"required": ["error"]},
            "properties": {"command": {"const": "search"}, "result": {"$ref": "#/$defs/SearchResult"}}
        },
        {
            "required": ["result"],
            "not": {"required": ["error"]},
            "properties": {"command": {"const": "publish"}, "result": {"$ref": "#/$defs/PublishResult"}}
        },
        {
            "required": ["result"],
            "not": {"required": ["error"]},
            "properties": {"command": {"const": "list"}, "result": {"$ref": "#/$defs/ListResult"}}
        }
    ])
)]
pub struct PluginsOutput {
    /// Always 3.
    schema_version: SchemaVersion,
    /// Version of the tool that wrote the document. Not a schema version.
    slopvac_version: NonEmptyString,
    /// The subcommand of `slopvac plugins` that ran.
    command: CommandName,
    /// What the command did. Absent when the command stopped with `error`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(transform = absent_not_null)]
    result: Option<CommandResult>,
    /// The notices of the run: the command's own notices in the order the command raised them,
    /// then one `credential-helper-anonymous` notice for each registry that served a request
    /// without a login, sorted by registry name.
    notices: Vec<Notice>,
    /// Why the command stopped. Absent when it completed.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(transform = absent_not_null)]
    error: Option<Failure>,
}

/// A subcommand that prints the document. The set grows as more subcommands take
/// `--format json`, so a consumer must tolerate a new value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[schemars(extend("x-slopvac-extensible" = true))]
pub enum CommandName {
    /// `plugins sync`.
    Sync,
    /// `plugins add`.
    Add,
    /// `plugins update`.
    Update,
    /// `plugins outdated`.
    Outdated,
    /// `plugins search`.
    Search,
    /// `plugins publish`.
    Publish,
    /// `plugins list`.
    List,
}

impl CommandName {
    /// The subcommand named `name`, when it prints the document.
    #[must_use]
    pub fn of(name: &str) -> Option<Self> {
        match name {
            "sync" => Some(Self::Sync),
            "add" => Some(Self::Add),
            "update" => Some(Self::Update),
            "outdated" => Some(Self::Outdated),
            "search" => Some(Self::Search),
            "publish" => Some(Self::Publish),
            "list" => Some(Self::List),
            _ => None,
        }
    }
}

/// The result of one command, by the shape of its `command`. The set grows with the
/// subcommands that print the document.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(untagged)]
#[schemars(extend("x-slopvac-extensible" = true))]
pub(crate) enum CommandResult {
    /// `plugins sync`.
    Sync(SyncResult),
    /// `plugins add`.
    Add(AddResult),
    /// `plugins update`.
    Update(UpdateResult),
    /// `plugins outdated`.
    Outdated(OutdatedResult),
    /// `plugins search`.
    Search(SearchResult),
    /// `plugins publish`.
    Publish(PublishResult),
    /// `plugins list`.
    List(ListResult),
}

/// What `plugins list` found: the built-in core, each locked plugin and each configured plugin
/// that the lock does not pin.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(transform = x_extensions)]
pub(crate) struct ListResult {
    /// The built-in core pack.
    pub(crate) core: Box<ListedCore>,
    /// One entry per locked plugin, in lock order.
    pub(crate) plugins: Vec<ListedPlugin>,
    /// The ids of the plugins that the config names and the lock does not pin, in config order.
    pub(crate) not_locked: Vec<String>,
}

/// The built-in core pack as `plugins list` shows it.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(transform = x_extensions)]
pub(crate) struct ListedCore {
    /// The version of the binary, which is the version of the core.
    pub(crate) version: String,
    /// What the core provides, with the globs of its manifest expanded as the loader expands
    /// them. Absent when the loader cannot list the core.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(transform = absent_not_null)]
    pub(crate) provides: Option<ListedProvides>,
    /// Why `provides` is absent although the loader should have listed the core. An empty
    /// listing is present with empty lists; a listing that could not be produced has this.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(transform = absent_not_null)]
    pub(crate) provides_failure: Option<ListedFailure>,
    /// The compat styles of the core, qualified as `styles` lists them. They restore 2.x levels
    /// for `slopvac migrate --preserve-behavior`. No file of the core pack holds them, so
    /// `provides.styles` omits them. Absent when the binary lists none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) compat_styles: Vec<String>,
}

/// One locked plugin as `plugins list` shows it.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(transform = x_extensions)]
pub(crate) struct ListedPlugin {
    /// The plugin id.
    pub(crate) id: String,
    /// The locked version.
    pub(crate) version: String,
    /// The locked kind, `data` or `code`.
    pub(crate) kind: String,
    /// Whether the installed tree is what the lock pins.
    pub(crate) state: ListedState,
    /// What the plugin provides, with the globs of its manifest expanded as the loader expands
    /// them. Absent when the installed tree is missing, changed or unreadable.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(transform = absent_not_null)]
    pub(crate) provides: Option<ListedProvides>,
    /// Why `provides` is absent for a plugin whose `state` is `installed`: the loader could not
    /// list its files, for a manifest or a glob it refuses or a tree it cannot read. A plugin
    /// that provides nothing has `provides` with empty lists and no failure; a plugin whose
    /// state is `not-installed` or `changed` has neither member.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(transform = absent_not_null)]
    pub(crate) provides_failure: Option<ListedFailure>,
    /// The value that `SLOPVAC_TRUST` takes to trust the plugin, when it is not the hash that
    /// `plugins trust` records: a data plugin read in place from a project directory, whose
    /// portable hash covers its id and path text (policies.md, section 1.6). Absent for any
    /// other plugin.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(transform = absent_not_null)]
    pub(crate) env_hash: Option<String>,
}

/// A listing that the loader could not produce for a pack.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(transform = x_extensions)]
pub struct ListedFailure {
    /// The code of the refusal, a registry code.
    pub(crate) code: KebabName,
    /// The reason, as the loader words it.
    pub(crate) reason: String,
}

impl ListedFailure {
    /// The failure with the registry code `code` and the text `reason`.
    #[must_use]
    pub fn new(code: &str, reason: &str) -> Self {
        Self {
            code: self::code(code),
            reason: reason.to_owned(),
        }
    }
}

/// How the installed tree of a locked plugin stands.
#[derive(Debug, Clone, Copy, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum ListedState {
    /// The tree is installed and is what the lock pins.
    Installed,
    /// No tree is installed.
    NotInstalled,
    /// A tree is there and differs from what the lock pins.
    Changed,
}

/// The files that a pack provides, by kind. Each list holds the pack-relative paths that the
/// loader finds after it expands the globs of the manifest, in the loader's order, once each.
#[derive(Debug, Default, Serialize, JsonSchema)]
#[schemars(transform = x_extensions)]
pub struct ListedProvides {
    /// Category files.
    pub categories: Vec<String>,
    /// Style files.
    pub styles: Vec<String>,
    /// Genre files.
    pub genres: Vec<String>,
    /// Terms files.
    pub terms: Vec<String>,
    /// Tagger files.
    pub taggers: Vec<String>,
    /// Config files.
    pub configs: Vec<String>,
    /// Blocklist files.
    pub blocklists: Vec<String>,
    /// Prime snippet files.
    pub prime: Vec<String>,
}

/// What `plugins sync` installed.
#[derive(Debug, Default, Serialize, JsonSchema)]
#[schemars(transform = x_extensions)]
pub(crate) struct SyncResult {
    /// One entry per locked plugin, in lock order.
    pub(crate) plugins: Vec<SyncedPlugin>,
}

/// One plugin that a sync handled.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(transform = x_extensions)]
pub(crate) struct SyncedPlugin {
    /// The plugin id.
    pub(crate) id: String,
    /// The locked version.
    pub(crate) version: String,
    /// What the sync did with it.
    pub(crate) change: SyncChange,
    /// True when a cached file of the plugin was not what it must be, so the sync removed it
    /// and fetched it again.
    pub(crate) repaired: bool,
}

/// What a sync did with one plugin.
#[derive(Debug, Clone, Copy, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum SyncChange {
    /// Extracted for the first time.
    Installed,
    /// Found installed.
    Unchanged,
    /// A modified tree was replaced.
    Reinstalled,
    /// A project directory was used in place.
    InPlace,
}

/// What `plugins add` wrote and installed.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(transform = x_extensions)]
pub(crate) struct AddResult {
    /// The plugin id.
    pub(crate) id: String,
    /// The config file that got the entry, as the text report names it.
    pub(crate) file: String,
    /// The version requirement of the new entry.
    pub(crate) version_requirement: String,
    /// The version that the lock pins.
    pub(crate) version: String,
    /// The install of the locked entry, as `plugins sync` reports it.
    pub(crate) plugins: Vec<SyncedPlugin>,
}

/// What `plugins update` did.
#[derive(Debug, Default, Serialize, JsonSchema)]
#[schemars(transform = x_extensions)]
pub(crate) struct UpdateResult {
    /// For each code plugin that the update moves, each difference of its new declaration from
    /// the most recent trusted record, in the order of the text report. Update finds them before
    /// it writes the lock.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = absent_not_null)]
    pub(crate) declaration_changes: Vec<DeclarationChange>,
    /// One entry per plugin that the update considered, in lock order.
    pub(crate) updates: Vec<UpdatedPlugin>,
}

/// One difference of a new declaration from the trusted one.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(transform = x_extensions)]
pub(crate) struct DeclarationChange {
    /// The plugin id.
    pub(crate) id: String,
    /// The version that the update moves to.
    pub(crate) version: String,
    /// The difference, in the wording of the trust gate, such as `network: false -> true`.
    pub(crate) change: String,
}

/// One plugin that an update considered.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(transform = x_extensions)]
pub(crate) struct UpdatedPlugin {
    /// The plugin id.
    pub(crate) id: String,
    /// The version that the lock pinned before the update.
    pub(crate) locked: String,
    /// What the update did.
    pub(crate) outcome: UpdateOutcome,
    /// The version that the lock pins now. Present when `outcome` is `updated`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(transform = absent_not_null)]
    pub(crate) to: Option<String>,
    /// The code of the refusal. Present when `outcome` is `refused`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(transform = absent_not_null)]
    pub(crate) refused: Option<String>,
    /// The extension API that the plugin targeted before and targets now, when it changed.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(transform = absent_not_null)]
    pub(crate) api_change: Option<ApiChange>,
    /// The plugins that the new version requires and the old one did not.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = absent_not_null)]
    pub(crate) requires_added: Vec<String>,
    /// The plugins that the old version required and the new one does not.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = absent_not_null)]
    pub(crate) requires_removed: Vec<String>,
    /// A newer version that the configured range does not allow.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(transform = absent_not_null)]
    pub(crate) outside_range: Option<String>,
}

/// What an update did with one plugin.
#[derive(Debug, Clone, Copy, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum UpdateOutcome {
    /// Moved to a newer version.
    Updated,
    /// Nothing newer in range.
    Unchanged,
    /// A newer version was found and refused.
    Refused,
}

/// An extension API change of an updated plugin.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(transform = x_extensions)]
pub(crate) struct ApiChange {
    /// The `slopvac_api` of the version the lock pinned.
    pub(crate) from: u64,
    /// The `slopvac_api` of the version the lock pins now.
    pub(crate) to: u64,
}

/// What `plugins outdated` found.
#[derive(Debug, Default, Serialize, JsonSchema)]
#[schemars(transform = x_extensions)]
pub(crate) struct OutdatedResult {
    /// One entry per locked plugin that has a newer version, in lock order.
    pub(crate) plugins: Vec<OutdatedPlugin>,
    /// One entry per plugin whose versions could not be listed, by id. The run exits 2 when
    /// this list is not empty.
    pub(crate) failed: Vec<OutdatedFailure>,
}

/// A locked plugin that has a newer version. It has `update`, `outside_range`, or both.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(
    transform = x_extensions,
    extend("anyOf" = [{"required": ["update"]}, {"required": ["outside_range"]}])
)]
pub(crate) struct OutdatedPlugin {
    /// The plugin id.
    pub(crate) id: String,
    /// The version that the lock pins.
    pub(crate) locked: String,
    /// The newest version that the configured range allows, which `plugins update` moves to.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(transform = absent_not_null)]
    pub(crate) update: Option<String>,
    /// A newer stable version that the configured range does not allow.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(transform = absent_not_null)]
    pub(crate) outside_range: Option<String>,
}

/// A plugin whose versions `plugins outdated` could not list.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(transform = x_extensions)]
pub(crate) struct OutdatedFailure {
    /// The plugin id.
    pub(crate) id: String,
    /// The code of the failure.
    pub(crate) code: KebabName,
    /// The reason, as the text report gives it.
    pub(crate) reason: String,
}

/// What `plugins search` found.
#[derive(Debug, Default, Serialize, JsonSchema)]
#[schemars(transform = x_extensions)]
pub(crate) struct SearchResult {
    /// The listings that match the query, best first. Each is what its index claims, and none
    /// is a verified identity.
    pub(crate) listings: Vec<SearchListing>,
}

/// One listing that a search found, as the first index in search order that lists it gives it.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(transform = x_extensions)]
pub(crate) struct SearchListing {
    /// The namespace that the listing claims.
    pub(crate) namespace: String,
    /// The plugin id.
    pub(crate) id: String,
    /// The listed version.
    pub(crate) version: String,
    /// `data` or `code`.
    pub(crate) kind: String,
    /// The extension API that the listed version targets.
    pub(crate) slopvac_api: u64,
    /// The display name.
    pub(crate) name: String,
    /// The description.
    pub(crate) description: String,
    /// The source that the listing claims.
    pub(crate) source: String,
    /// The publisher key that the listing claims.
    pub(crate) publisher_key: ListedKey,
    /// Every index that lists it, in search order.
    pub(crate) listed_by: Vec<ListedBy>,
    /// True when another listing has the same namespace and id with another source or key.
    pub(crate) conflicting: bool,
    /// True when the listing claims the first-party namespace and the default index does not
    /// list it.
    pub(crate) not_in_default: bool,
}

/// The publisher key of a listing.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(transform = x_extensions)]
pub(crate) struct ListedKey {
    /// The minisign key id.
    pub(crate) key_id: String,
    /// The SHA-256 fingerprint of the public key.
    pub(crate) fingerprint: String,
}

/// One index that lists a listing.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(transform = x_extensions)]
pub(crate) struct ListedBy {
    /// The index name.
    pub(crate) index: String,
    /// The time of the fetch of the cached copy that the search read. Absent when the search
    /// read the index fresh.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(transform = absent_not_null)]
    pub(crate) cached_at: Option<String>,
}

/// What `plugins publish` pushed.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(transform = x_extensions)]
#[non_exhaustive]
pub struct PublishResult {
    /// The plugin id.
    id: String,
    /// The version, which is the tag.
    version: String,
    /// The repository, as `--to` named it.
    destination: String,
    /// The digest of the artifact that the tag names.
    digest: String,
    /// What the push did.
    outcome: PublishOutcome,
}

/// What a push did.
#[derive(Debug, Clone, Copy, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum PublishOutcome {
    /// The artifact went up and the tag now names it.
    Published,
    /// The tag already named the artifact, so nothing was sent.
    Unchanged,
}

impl PublishResult {
    /// The result of a push of plugin `id` at `version` to `destination`, an artifact with
    /// `digest`, that gave `pushed`. Each value is escaped for one line.
    #[must_use]
    pub fn new(
        id: &str,
        version: &str,
        destination: &str,
        digest: &str,
        pushed: crate::publish::Pushed,
    ) -> Self {
        let outcome = match pushed {
            crate::publish::Pushed::Unchanged => PublishOutcome::Unchanged,
            // `Pushed` is non-exhaustive: an outcome other than `Unchanged` stored the artifact.
            _ => PublishOutcome::Published,
        };
        let line = slopvac_sanitize::line;
        Self {
            id: line(id),
            version: line(version),
            destination: line(destination),
            digest: line(digest),
            outcome,
        }
    }
}

/// The failure that stopped the command: the code and the message of the `error[<code>]` line
/// that the command prints on standard error.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(transform = x_extensions)]
pub(crate) struct Failure {
    /// The stable error code.
    code: KebabName,
    /// The message.
    message: NonEmptyString,
}

impl PluginsOutput {
    /// The document of a run of `command` that gave `ran`, with `notices`.
    pub(crate) fn new(
        command: CommandName,
        ran: Result<CommandResult, (&str, String)>,
        notices: Vec<Notice>,
    ) -> Self {
        let (result, error) = match ran {
            Ok(result) => (Some(result), None),
            Err((code, message)) => (None, Some(Failure::new(code, message))),
        };
        Self {
            schema_version: SchemaVersion,
            slopvac_version: version(),
            command,
            result,
            notices,
            error,
        }
    }

    /// The document of a run of `command` that stopped before the command ran, with the error
    /// `code` and `message`, and no notice.
    #[must_use]
    pub fn failed(command: CommandName, code: KebabName, message: String) -> Self {
        Self {
            schema_version: SchemaVersion,
            slopvac_version: version(),
            command,
            result: None,
            notices: Vec::new(),
            error: Some(Failure::of(code, message)),
        }
    }

    /// The document with `notices` in place of its own.
    pub(crate) fn with_notices(mut self, notices: Vec<Notice>) -> Self {
        self.notices = notices;
        self
    }

    /// The document as it prints: indented JSON and a newline.
    #[must_use]
    pub fn to_json(&self) -> String {
        #[expect(
            clippy::expect_used,
            reason = "the document holds strings, numbers, booleans and lists only, which always serialize"
        )]
        let mut text = serde_json::to_string_pretty(self)
            .map(slopvac_sanitize::json_document)
            .expect("the document serializes");
        text.push('\n');
        text
    }
}

impl Failure {
    fn new(code: &str, message: String) -> Self {
        #[expect(
            clippy::expect_used,
            reason = "every code of the group is a registry constant, which the registry tests hold to kebab-case"
        )]
        let code = KebabName::new(code).expect("an error code is kebab-case");
        Self::of(code, message)
    }

    fn of(code: KebabName, message: String) -> Self {
        Self {
            message: non_empty(message, &code),
            code,
        }
    }
}

/// `text`, or `code` when `text` is empty.
fn non_empty(text: String, code: &KebabName) -> NonEmptyString {
    #[expect(
        clippy::expect_used,
        reason = "a kebab-case code is never empty, so the fallback is not empty either"
    )]
    NonEmptyString::new(text)
        .or_else(|_| NonEmptyString::new(code.as_str()))
        .expect("a code is not empty")
}

fn version() -> NonEmptyString {
    #[expect(
        clippy::expect_used,
        reason = "the package version is set at build time and is not empty"
    )]
    NonEmptyString::new(env!("CARGO_PKG_VERSION")).expect("the package version is not empty")
}

/// The notice with `code` at `level` and `message`, which the caller has escaped for one line
/// as the text report escapes it.
pub(crate) fn notice(level: NoticeLevel, code: &str, message: String) -> Notice {
    #[expect(
        clippy::expect_used,
        reason = "every notice code of the group is a registry constant, which the registry tests hold to kebab-case"
    )]
    let code = KebabName::new(code).expect("a notice code is kebab-case");
    let message = non_empty(message, &code);
    Notice::from_catalog(level, NoticeMessage::new(code, message))
}

/// The error code `code`, a registry constant.
pub(crate) fn code(code: &str) -> KebabName {
    #[expect(
        clippy::expect_used,
        reason = "every code of the group is a registry constant, which the registry tests hold to kebab-case"
    )]
    KebabName::new(code).expect("an error code is kebab-case")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_json_document_escapes_bidi_controls_and_reads_back() {
        let message = "bad path a\u{202e}b\u{85}c".to_owned();
        let code = KebabName::new("plugin-failed").expect("kebab");
        let text = PluginsOutput::failed(CommandName::Search, code, message.clone()).to_json();
        assert!(text.contains("a\\u202eb\\u0085c"), "{text}");
        let back: serde_json::Value = serde_json::from_str(&text).expect("json");
        assert_eq!(back["error"]["message"], message);
    }
}
