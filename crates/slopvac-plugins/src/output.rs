//! The machine output of the `plugins` commands that reach a registry: the one JSON document that
//! `--format json` prints in place of the text report (plugins.md, section 8.1). Its schema is
//! `schemas/v3/plugins-output.schema.json`, which `slopvac-schemas` generates from these types.

use schemars::JsonSchema;
use serde::Serialize;
use slopvac_model::{
    KebabName, NonEmptyString, Notice, NoticeLevel, NoticeMessage, SchemaVersion, absent_not_null,
    x_extensions,
};

/// The document that `slopvac plugins sync`, `add` and `update` print with `--format json` or
/// `--json`. It holds what the text report prints, and the notices that the text report prints
/// as `notice[<code>]: <message>` lines. A run that completes has `result`; a run that stops has
/// `error` and no `result`. Both carry the notices raised so far. Exactly one of `result` and
/// `error` is present, and `result` has the shape of `command`. The exit code is that of the
/// text report. Unknown keys are errors, and keys that start with `x-` are ignored. Semantics
/// are specified in docs/contract/plugins.md, section 8.1.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(
    transform = x_extensions,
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
}

impl CommandName {
    /// The subcommand named `name`, when it prints the document.
    #[must_use]
    pub fn of(name: &str) -> Option<Self> {
        match name {
            "sync" => Some(Self::Sync),
            "add" => Some(Self::Add),
            "update" => Some(Self::Update),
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

    /// The document as it prints: indented JSON and a newline.
    #[must_use]
    pub fn to_json(&self) -> String {
        #[expect(
            clippy::expect_used,
            reason = "the document holds strings, numbers, booleans and lists only, which always serialize"
        )]
        let mut text = serde_json::to_string_pretty(self).expect("the document serializes");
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
