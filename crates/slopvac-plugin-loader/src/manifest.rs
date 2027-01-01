//! The `slopvac-plugin.toml` manifest.
//!
//! The reader follows `schemas/v3/plugin-manifest.schema.json` and `docs/contract/plugins.md`.
//! Every error carries a JSON Pointer to the offending value. A missing key and an unknown key
//! point at the table that holds them, as the conformance corpus expects.

use std::fmt;
use std::io::Read;

use crate::messages::PackMessage;
use schemars::{JsonSchema, Schema, json_schema};
use semver::{Version, VersionReq};
use serde_json::Value as Json;
use slopvac_model::{ApiVersion, PluginId, absent_not_null, if_then, number_at_most, x_extensions};
use slopvac_plugins::sign::RESERVED_ID;
use toml::{Table, Value};

/// The `schema_version` that the manifest reader accepts, and that `slopvac --version --json`
/// reports for `plugin-manifest`.
pub const MANIFEST_SCHEMA_VERSION: u32 = 3;

/// Largest manifest the reader accepts, in bytes. `plugins add` and `plugins update` apply the
/// same cap before they lock a plugin.
const MAX_MANIFEST_BYTES: u64 = slopvac_plugins::MAX_PLUGIN_MANIFEST_BYTES;

type Result<T> = std::result::Result<T, ManifestError>;

/// Why a manifest was refused. Text taken from the file is kept raw and escaped once, in
/// `Display`.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ManifestError {
    /// The manifest breaks the contract at `pointer`.
    #[error("{}: {}", pointer_text(.pointer), slopvac_sanitize::line(.message))]
    Invalid {
        /// JSON Pointer to the offending value; empty for the whole file.
        pointer: String,
        /// What is wrong.
        message: String,
    },
    /// Two recipe hooks of one plugin claim the same harness, so a bare `setup <harness>` could
    /// not name one of them (plugin-protocol.md, section 4.3).
    #[error("{}: {}", pointer_text(.pointer), crate::messages::harness_collision_in_plugin(.harness, .hooks))]
    HarnessCollision {
        /// JSON Pointer to the `harnesses` list that repeats a harness.
        pointer: String,
        /// The harness two hooks claim.
        harness: String,
        /// The ids of the recipe hooks that claim it.
        hooks: Vec<String>,
    },
    /// The manifest could not be read.
    #[error("cannot read the manifest")]
    Read(#[from] slopvac_fs::Error),
}

impl ManifestError {
    /// The JSON Pointer of an invalid value, if the manifest was read.
    #[must_use]
    pub fn pointer(&self) -> Option<&str> {
        match self {
            Self::Invalid { pointer, .. } | Self::HarnessCollision { pointer, .. } => Some(pointer),
            Self::Read(_) => None,
        }
    }
}

/// The reason a TOML syntax error gives, without the text that caused it: the parser's own
/// message can quote the input.
fn toml_message(e: &toml::de::Error) -> String {
    e.span().map_or_else(
        || "not valid TOML".to_owned(),
        |span| format!("not valid TOML at byte {}", span.start),
    )
}

fn pointer_text(pointer: &str) -> String {
    if pointer.is_empty() {
        "/".to_owned()
    } else {
        slopvac_sanitize::line(pointer)
    }
}

/// The refusal of a `slopvac_api` that is not an integer in the range a manifest allows.
fn api_out_of_range() -> ManifestError {
    err(
        "/slopvac_api",
        format!("must be an integer from 1 to {}", u32::MAX),
    )
}

fn err(pointer: &str, message: impl Into<String>) -> ManifestError {
    ManifestError::Invalid {
        pointer: pointer.to_owned(),
        message: message.into(),
    }
}

/// What a plugin is: data only, or data plus a plugin command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, JsonSchema)]
#[schemars(rename_all = "lowercase", inline)]
#[non_exhaustive]
pub enum PluginKind {
    /// Rules, styles, genres, terms and taggers. No code.
    Data,
    /// Adds a command for the host to run.
    Code,
}

/// A path inside a plugin: relative, with forward slashes and no `..` segment. A glob is allowed.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, JsonSchema)]
// The pattern refuses what `PluginPath::parse` refuses: a leading `/`, a drive letter, a backslash
// anywhere and a `..` segment. Negated classes stand for "any character", newline included,
// because the engines disagree on what `.` matches.
#[schemars(
    rename = "PackPath",
    with = "String",
    extend(
        "minLength" = 1,
        "pattern" = r"^(?![/\\])(?![A-Za-z]:)(?=[^\\]*(?![\s\S]))(?!([^/]*/)*\.\.(/|(?![\s\S])))"
    )
)]
pub struct PluginPath(String);

impl PluginPath {
    /// The path as written.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub(crate) fn parse(s: &str) -> std::result::Result<Self, String> {
        let drive = s
            .as_bytes()
            .get(..2)
            .is_some_and(|b| b[0].is_ascii_alphabetic() && b[1] == b':');
        let reason = if s.is_empty() {
            "a plugin path must not be empty"
        } else if s.starts_with('/') {
            "a plugin path must be relative"
        } else if drive {
            "a plugin path must not start with a drive letter"
        } else if s.contains('\\') {
            "a plugin path must use forward slashes"
        } else if s.split('/').any(|segment| segment == "..") {
            "a plugin path must not leave the plugin with a `..` segment"
        } else {
            return Ok(Self(s.to_owned()));
        };
        Err(reason.to_owned())
    }
}

impl fmt::Display for PluginPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&slopvac_sanitize::line(&self.0))
    }
}

/// A list of plugin paths with no repeats.
#[derive(JsonSchema)]
// Schema only. The reader checks the repeats itself in `Obj::strings`.
#[schemars(with = "Vec<PluginPath>", extend("uniqueItems" = true))]
struct PathList;

/// Version requirement: comma-separated comparators, each an optional operator (^ ~ = > >= < <=)
/// and a version with one to three numeric parts. A pre-release suffix, `-` and dot-separated
/// segments, is allowed only after all three parts, MAJOR.MINOR.PATCH; a version with one or
/// two parts takes none. Numbers have no leading
/// zeros and a pre-release has no empty segment, as in the Semver def of common.schema.json.
/// Spaces are allowed after an operator and around a comma, and nowhere else: no leading or
/// trailing space, no newline.
#[derive(JsonSchema)]
// Schema only. `parse_requirement` checks the same grammar on the value.
#[schemars(rename = "VersionReq", with = "String", transform = version_req_pattern)]
struct VersionRequest;

/// The `homepage` member: absent or a URI with a scheme and no user-info in its authority, the
/// part of `check_uri` that a pattern can state. The rest of the value holds no white space
/// (Unicode `White_Space`, as `char::is_whitespace`) and no control character, which the reader
/// also refuses. The engines read `\s` differently, so the set is spelled out.
fn homepage(schema: &mut Schema) {
    absent_not_null(schema);
    schema.insert(
        "pattern".into(),
        Json::from(
            r"^[A-Za-z][A-Za-z0-9+.-]*:(?!((?!//)[^\n])*//[^/?#]*@)[^\x00-\x20\x7F-\xA0\u1680\u2000-\u200A\u2028\u2029\u202F\u205F\u3000]*(?![\s\S])",
        ),
    );
}

/// The `package_description` member: absent or one line, with no control character and no line
/// or paragraph separator, as `check_description` reads it.
fn one_line(schema: &mut Schema) {
    absent_not_null(schema);
    schema.insert(
        "pattern".into(),
        Json::from(r"^[^\x00-\x1F\x7F-\x9F\u2028\u2029]*(?![\s\S])"),
    );
}

/// The `package_source` member: absent or an `https` URL whose authority is a host name alone,
/// as `check_source` reads it. The labels hold letters, digits, `-` and non-ASCII characters, and
/// the last label starts with a letter or a non-ASCII character. The rest holds no white space or
/// control character.
fn package_source(schema: &mut Schema) {
    absent_not_null(schema);
    schema.insert(
        "pattern".into(),
        Json::from(concat!(
            r"^https://",
            r"(?:[^\x00-\x2C\x2E\x2F\x3A-\x40\x5B-\x60\x7B-\xA0\u1680\u2000-\u200A\u2028\u2029\u202F\u205F\u3000]+\.)*",
            r"[^\x00-\x40\x5B-\x60\x7B-\xA0\u1680\u2000-\u200A\u2028\u2029\u202F\u205F\u3000]",
            r"[^\x00-\x2C\x2E\x2F\x3A-\x40\x5B-\x60\x7B-\xA0\u1680\u2000-\u200A\u2028\u2029\u202F\u205F\u3000]*",
            r"(?:[/?#][^\x00-\x20\x7F-\xA0\u1680\u2000-\u200A\u2028\u2029\u202F\u205F\u3000]*)?",
            r"(?![\s\S])",
        )),
    );
}

/// Most comparators in a requirement, as `semver::VersionReq::parse` enforces.
const MAX_COMPARATORS: usize = 32;

/// The `VersionReq` pattern. Each number runs from 0 to `u64::MAX` and the requirement holds at
/// most [`MAX_COMPARATORS`] comparators, both as the reader enforces.
fn version_req_pattern(schema: &mut Schema) {
    let n = format!("({})", number_at_most(u64::MAX));
    let id = r"(0|[1-9][0-9]*|[0-9]*[A-Za-z-][0-9A-Za-z-]*)";
    let comparator = format!(r"((\^|~|=|>=|<=|>|<) *)?{n}(\.{n}(\.{n}(-{id}(\.{id})*)?)?)?");
    let more = MAX_COMPARATORS - 1;
    schema.insert(
        "pattern".into(),
        Json::String(format!(
            r"^{comparator}( *, *{comparator}){{0,{more}}}(?![\s\S])"
        )),
    );
}

/// Point `schema` at the shared definition `target` and drop the shape that Rust derived.
fn point_at(schema: &mut Schema, target: &str) {
    schema.remove("type");
    schema.insert("$ref".into(), Json::from(target));
}

fn plugin_id(schema: &mut Schema) {
    point_at(schema, "common.schema.json#/$defs/ExternalPluginId");
}

fn semver(schema: &mut Schema) {
    point_at(schema, "common.schema.json#/$defs/Semver");
}

/// Every member is optional: the reader treats an absent key as an empty list.
fn provides_schema(schema: &mut Schema) {
    x_extensions(schema);
    schema.remove("required");
}

/// Files the plugin contributes, as paths or globs inside the plugin. Each path holds one
/// artifact of the named kind, and the host validates it against that schema.
///
/// The schema checks each entry as a path. The glob limits (512 bytes, nesting depth 8, 256
/// commas, and the size of the expanded pattern) apply when the host loads the plugin, as
/// `plugin-glob-too-complex`, not when it reads the manifest, so an otherwise schema-valid
/// manifest can still fail at load. See policies.md, section 1.9.
#[derive(Debug, Clone, Default, PartialEq, Eq, JsonSchema)]
#[schemars(transform = provides_schema)]
#[non_exhaustive]
pub struct Provides {
    /// Category files (category.schema.json).
    #[schemars(with = "PathList")]
    pub categories: Vec<PluginPath>,
    /// Style files (style.schema.json).
    #[schemars(with = "PathList")]
    pub styles: Vec<PluginPath>,
    /// Genre files (genre.schema.json).
    #[schemars(with = "PathList")]
    pub genres: Vec<PluginPath>,
    /// Terms files (terms.schema.json).
    #[schemars(with = "PathList")]
    pub terms: Vec<PluginPath>,
    /// Declarative tagger files (tagger.schema.json).
    #[schemars(with = "PathList")]
    pub taggers: Vec<PluginPath>,
    /// Config files that a project may extend as `<plugin>:<name>` (config.schema.json).
    #[schemars(
        description = "Config files that a project may extend as <plugin>:<name> (config.schema.json)."
    )]
    #[schemars(with = "PathList")]
    pub configs: Vec<PluginPath>,
    /// Markdown snippets that `slopvac prime` appends to a topic.
    #[schemars(with = "PathList")]
    pub prime: Vec<PluginPath>,
    /// Word blocklist files (blocklist.schema.json).
    #[schemars(with = "PathList")]
    pub blocklists: Vec<PluginPath>,
}

impl Provides {
    /// Whether a synced data load must ask for trust before it reads these files: true when
    /// any kind but `prime` lists a file, because the load reads every kind except `prime`
    /// snippets.
    #[must_use]
    pub fn needs_data_trust(&self) -> bool {
        // Every field is named and none is skipped by a rest pattern, so a new kind of file
        // breaks the build here until someone decides whether the load reads it.
        let Self {
            categories,
            styles,
            genres,
            terms,
            taggers,
            configs,
            prime: _,
            blocklists,
        } = self;
        [
            categories, styles, genres, terms, taggers, configs, blocklists,
        ]
        .iter()
        .any(|files| !files.is_empty())
    }
}

/// A plugin this plugin needs.
#[derive(Debug, Clone, PartialEq, Eq, JsonSchema)]
#[schemars(transform = x_extensions)]
#[non_exhaustive]
pub struct Requirement {
    /// The required plugin.
    pub id: PluginId,
    /// The versions that satisfy the requirement.
    #[schemars(with = "VersionRequest")]
    pub version: VersionReq,
}

impl Requirement {
    /// Require `id` at the versions `version` allows.
    #[must_use]
    pub fn new(id: PluginId, version: VersionReq) -> Self {
        Self { id, version }
    }
}

/// One hook a plugin may offer.
#[derive(Debug, Clone, PartialEq, Eq, JsonSchema)]
#[non_exhaustive]
pub struct HookDecl {
    /// Hook kind, such as `tagger`. The form is checked; unknown kinds pass.
    pub kind: String,
    /// Plugin-local hook id.
    pub id: String,
    /// The binary formats a `binary-extractor` hook reads, at least one and each once, from
    /// [`BINARY_FORMATS`]. Empty for every other kind, which may not set the key.
    pub formats: Vec<String>,
    /// The context kinds a `tagger` hook may emit, at least one and each once, each a slug.
    /// Empty for every other kind, which may not set the key.
    pub tags: Vec<String>,
    /// The file suffixes an `extractor` hook reads, such as `.adoc`, at least one and each once.
    /// Empty for every other kind, which may not set the key.
    pub suffixes: Vec<String>,
    /// The agent harnesses a `recipe` hook plans for, at least one and each once, each a slug.
    /// No two recipe hooks of one plugin list the same harness. Empty for every other kind,
    /// which may not set the key.
    pub harnesses: Vec<String>,
}

impl HookDecl {
    /// Declare a hook of `kind` with the plugin-local `id` and no formats or claims.
    #[must_use]
    pub fn new(kind: impl Into<String>, id: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            id: id.into(),
            formats: Vec::new(),
            tags: Vec::new(),
            suffixes: Vec::new(),
            harnesses: Vec::new(),
        }
    }

    /// The claim list of this hook's kind, which a route must fall within: `tags` for a tagger,
    /// `suffixes` for an extractor, `harnesses` for a recipe and `formats` for a binary
    /// extractor. Empty for every other kind.
    #[must_use]
    pub fn claims(&self) -> &[String] {
        match self.kind.as_str() {
            TAGGER_KIND => &self.tags,
            EXTRACTOR_KIND => &self.suffixes,
            RECIPE_KIND => &self.harnesses,
            BINARY_EXTRACTOR_KIND => &self.formats,
            _ => &[],
        }
    }
}

/// The hook kind that must list the context kinds it emits in `tags`.
pub const TAGGER_KIND: &str = "tagger";
/// The hook kind that must list the file suffixes it reads in `suffixes`.
pub const EXTRACTOR_KIND: &str = "extractor";
/// The hook kind that must list the agent harnesses it plans for in `harnesses`.
pub const RECIPE_KIND: &str = "recipe";

/// The hook kind that must list the binary formats it reads.
pub const BINARY_EXTRACTOR_KIND: &str = "binary-extractor";

/// The binary format ids a manifest may declare: the `BinaryFormat` list of the plugin protocol
/// (plugin-protocol.md, section 5.5.1). The manifest applies the list strictly, so an id outside
/// it is refused.
pub const BINARY_FORMATS: &[&str] = &[
    "docx",
    "docm",
    "dotx",
    "dotm",
    "pptx",
    "pptm",
    "ppsx",
    "ppsm",
    "potx",
    "potm",
    "xlsx",
    "xlsm",
    "xltx",
    "xltm",
    "odt",
    "odp",
    "ods",
    "drawio-png",
    "excalidraw-png",
    "plantuml-png",
];

/// How the host runs a plugin's `command`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, JsonSchema)]
#[schemars(rename_all = "lowercase", inline)]
#[non_exhaustive]
pub enum PluginRuntime {
    /// A program from the plugin, or a bare name the plugin's own environment provides.
    #[default]
    Native,
    /// A script of the plugin, run by a managed Python interpreter.
    Python,
}

/// One or more characters that are not Unicode `White_Space`, the set `char::is_whitespace` uses,
/// which is the check the reader makes. The engines read `\S` differently, so the set is spelled
/// out.
const NO_WHITESPACE: &str =
    r"^[^\x09-\x0D\x20\x85\xA0\u1680\u2000-\u200A\u2028\u2029\u202F\u205F\u3000]+(?![\s\S])";

/// A native `command` as the schema publishes it: segments split at `/`, none of them empty or a
/// lone `.`. It is the check of `parse_runtime` in pattern form, and
/// `slopvac-schemas/tests/manifest_agreement.rs` holds the two to the same verdict.
const NATIVE_COMMAND: &str = r"^(?:[^/.][^/]*|\.[^/]+)(?:/(?:[^/.][^/]*|\.[^/]+))*(?![\s\S])";

/// The `python` member: a [`VersionRequest`] with no whitespace, short enough that it can never
/// pass for an option, and absent unless the runtime is Python.
fn python_request(schema: &mut Schema) {
    absent_not_null(schema);
    schema.insert("$ref".into(), Json::from("#/$defs/VersionReq"));
    schema.remove("type");
    schema.insert("maxLength".into(), Json::from(64));
    schema.insert("pattern".into(), Json::from(NO_WHITESPACE));
}

/// An environment variable name, listed once.
fn env_names(schema: &mut Schema) {
    schema.insert("uniqueItems".into(), Json::from(true));
    schema.insert(
        "items".into(),
        Json::from(json_schema!({"type": "string", "pattern": r"^[A-Z_][A-Z0-9_]*(?![\s\S])"})),
    );
}

/// The `[plugin]` table as the published schema writes it. The declaration members (`network`,
/// `hooks`, `features`) come from the protocol schema's `PluginDeclaration`, so the Rust fields
/// for them, and the flat feature lists, are replaced by that reference. Only `command` is
/// required here; the reference requires the rest.
fn plugin_schema(schema: &mut Schema) {
    let protocol = "plugin-protocol.schema.json#/$defs/";
    if let Some(Json::Object(properties)) = schema.get_mut("properties") {
        for flat in ["network", "features_required", "features_optional"] {
            properties.remove(flat);
        }
        // The published `args` member carries no description.
        if let Some(Json::Object(args)) = properties.get_mut("args") {
            args.remove("description");
        }
        properties.insert(
            "hooks".into(),
            Json::from(json_schema!({
                "type": "array",
                "items": {
                    "$ref": format!("{protocol}HookDecl"),
                    "patternProperties": {"^x-": {}},
                    "unevaluatedProperties": false,
                    // The manifest lists every claim its hooks may make (plugin-protocol.md,
                    // section 4.3); an `initialize` reply may leave one out.
                    "allOf": [
                        {
                            "if": {"properties": {"kind": {"const": TAGGER_KIND}}, "required": ["kind"]},
                            "then": {"required": ["tags"]}
                        },
                        {
                            "if": {"properties": {"kind": {"const": EXTRACTOR_KIND}}, "required": ["kind"]},
                            "then": {"required": ["suffixes"]}
                        },
                        {
                            "if": {"properties": {"kind": {"const": RECIPE_KIND}}, "required": ["kind"]},
                            "then": {"required": ["harnesses"]}
                        }
                    ]
                }
            })),
        );
        properties.insert(
            "features".into(),
            Json::from(json_schema!({
                "type": "object",
                "properties": {"required": true, "optional": true},
                "patternProperties": {"^x-": {}},
                "additionalProperties": false
            })),
        );
    }
    // The reference to `PluginDeclaration` already makes the value an object.
    schema.remove("type");
    schema.insert(
        "allOf".into(),
        Json::from([Json::from(
            json_schema!({"$ref": format!("{protocol}PluginDeclaration")}),
        )]),
    );
    schema.insert("required".into(), Json::from(["command"]));
    let python = Json::from(
        json_schema!({"properties": {"runtime": {"const": "python"}}, "required": ["runtime"]}),
    );
    let then = Json::from(json_schema!({
        "properties": {
            "command": {
                "description": "With runtime python, a script inside the plugin that the interpreter runs.",
                "$ref": "#/$defs/PackPath",
                "pattern": "^[^-]"
            }
        },
        "required": ["python"]
    }));
    let mut conditional = if_then(&python, &then);
    // Any other runtime, an absent one included, is native.
    conditional["else"] = Json::from(json_schema!({
        "properties": {"command": {"pattern": NATIVE_COMMAND}},
        "not": {"required": ["python"]}
    }));
    if let Json::Object(map) = conditional {
        for (key, value) in map {
            schema.insert(key, value);
        }
    }
    schema.insert(
        "patternProperties".into(),
        Json::from(json_schema!({"^x-": {}})),
    );
    schema.insert("unevaluatedProperties".into(), Json::from(false));
}

/// How to run the code plugin, plus its pre-spawn declaration. The declaration fields (network,
/// hooks, features) sit flat in this table, so the host reads them from the same bytes that it
/// hashes. See the PluginDeclaration def in plugin-protocol.schema.json. The manifest closes the
/// hook entries and the features table: they take only the declared keys and x- keys, so the
/// hashed bytes carry no unreviewed data.
#[expect(
    clippy::doc_markdown,
    reason = "the text is the published schema description, which names the definitions without backticks"
)]
#[derive(Debug, Clone, PartialEq, Eq, JsonSchema)]
#[schemars(rename = "Plugin", transform = plugin_schema)]
#[non_exhaustive]
pub struct PluginTable {
    /// Executable inside the plugin, or a bare name that the plugin's own environment provides.
    /// With runtime python it is a script inside the plugin (PackPath, no leading dash).
    #[expect(
        clippy::doc_markdown,
        reason = "the text is the published schema description, which names the definitions without backticks"
    )]
    #[schemars(length(min = 1))]
    pub command: String,
    /// How the host runs the command. native (the default) runs it as a program from the plugin.
    /// python runs it as a script of the plugin in a managed Python environment that sync builds
    /// from the plugin's pylock.toml (threat-model.md section 6.6).
    pub runtime: PluginRuntime,
    /// The Python version request for the managed environment, for example 3.12. Required with
    /// runtime python and invalid otherwise. It is a VersionReq without whitespace, so it can
    /// never start with a dash that uv would read as an option.
    #[expect(
        clippy::doc_markdown,
        reason = "the text is the published schema description, which names the definitions without backticks"
    )]
    #[schemars(transform = python_request)]
    pub python: Option<String>,
    /// Arguments.
    pub args: Vec<String>,
    /// Names of environment variables the plugin may receive when the user allows them. Nothing
    /// else passes through.
    #[schemars(transform = env_names)]
    pub env: Vec<String>,
    /// Whether the plugin may open connections.
    pub network: bool,
    /// The hooks the plugin may offer.
    pub hooks: Vec<HookDecl>,
    /// Features the plugin requires.
    pub features_required: Vec<String>,
    /// Features the plugin may use.
    pub features_optional: Vec<String>,
}

impl PluginTable {
    /// A plugin table that runs `command` with no arguments, environment, hooks or features. Set
    /// the other public fields to fill it in.
    #[must_use]
    pub fn new(command: impl Into<String>, network: bool) -> Self {
        Self {
            command: command.into(),
            runtime: PluginRuntime::Native,
            python: None,
            args: Vec::new(),
            env: Vec::new(),
            network,
            hooks: Vec::new(),
            features_required: Vec::new(),
            features_optional: Vec::new(),
        }
    }
}

/// The manifest as the published schema writes it. The reader checks `schema_version` and then
/// drops it, so it has no Rust field; the schema adds it. `provides` and `requires` may be
/// absent, and a code plugin needs a `plugin` table that a data plugin must not have.
fn manifest_schema(schema: &mut Schema) {
    x_extensions(schema);
    if let Some(Json::Object(properties)) = schema.get_mut("properties") {
        properties.insert(
            "schema_version".into(),
            Json::from(json_schema!({"$ref": "common.schema.json#/$defs/SchemaVersion"})),
        );
    }
    schema.insert(
        "required".into(),
        Json::from(["schema_version", "id", "version", "slopvac_api", "kind"]),
    );
    let code = Json::from(json_schema!({"properties": {"kind": {"const": "code"}}}));
    let mut conditional = if_then(&code, &Json::from(json_schema!({"required": ["plugin"]})));
    conditional["else"] = Json::from(json_schema!({"not": {"required": ["plugin"]}}));
    schema.insert("allOf".into(), Json::from([conditional]));
}

/// A parsed `slopvac-plugin.toml`. The reader refuses a file over 262144 bytes (256 KiB). The
/// schema cannot state that cap, because JSON Schema bounds no document size, so an otherwise
/// schema-valid file over it still fails the reader.
#[derive(Debug, Clone, PartialEq, Eq, JsonSchema)]
#[schemars(transform = manifest_schema)]
#[non_exhaustive]
pub struct Manifest {
    /// Plugin id. It prefixes every rule id the plugin provides. `core` is reserved for the
    /// built-in plugin.
    #[schemars(transform = plugin_id)]
    pub id: PluginId,
    /// Plugin version.
    #[schemars(with = "String", transform = semver)]
    pub version: Version,
    /// Plugin extension API the plugin was written for. A host that implements a lower version
    /// refuses the plugin.
    pub slopvac_api: ApiVersion,
    /// data: a data plugin, which holds declarative files only and forbids a plugin table. code:
    /// a code plugin, which requires the plugin table and runs as a subprocess. Either kind may
    /// provide data files.
    pub kind: PluginKind,
    /// One-line description.
    #[schemars(length(min = 1), transform = absent_not_null)]
    pub description: Option<String>,
    /// SPDX license expression.
    #[schemars(length(min = 1), transform = absent_not_null)]
    pub license: Option<String>,
    /// Home page URI. It has a scheme and no user-info, so it carries no credentials.
    #[schemars(url, transform = homepage)]
    pub homepage: Option<String>,
    /// The package description that a third-party `plugins build` publishes as the
    /// `org.opencontainers.image.description` annotation: one line of at most 300 characters, with
    /// no control character and no line or paragraph separator.
    /// It is separate from `description`, so a plugin that does not set it publishes none.
    #[schemars(length(min = 1, max = 300), transform = one_line)]
    pub package_description: Option<String>,
    /// The source repository that a third-party `plugins build` publishes as the
    /// `org.opencontainers.image.source` annotation: an `https` URL of at most 512 characters
    /// whose authority is a host name, with no user-info, no port and no white space. The host
    /// name has no trailing dot. The loader alone also refuses a host name that IDNA does not allow.
    #[schemars(length(min = 1, max = 512), transform = package_source)]
    pub package_source: Option<String>,
    /// Files the plugin contributes.
    pub provides: Provides,
    /// Plugins this plugin needs. The host resolves them before it loads this one.
    pub requires: Vec<Requirement>,
    /// The plugin table; present exactly when `kind` is [`PluginKind::Code`].
    // The published schema keeps its wording: it has not been reworded to plugin yet.
    #[schemars(
        description = "The plugin table; present exactly when `kind` is [`PackKind::Code`].",
        transform = absent_not_null
    )]
    pub plugin: Option<PluginTable>,
}

impl Manifest {
    /// Parse manifest text. The id `core` is reserved for the built-in plugin and is refused.
    pub fn parse(text: &str) -> Result<Self> {
        Self::parse_with(text, false)
    }

    /// Parse manifest text, accepting the reserved id `core`. Only the loader calls this, and it
    /// accepts the manifest only for the built-in core plugin.
    pub(crate) fn parse_allowing_core(text: &str) -> Result<Self> {
        Self::parse_with(text, true)
    }

    fn parse_with(text: &str, allow_core: bool) -> Result<Self> {
        if u64::try_from(text.len()).map_or(true, |n| n > MAX_MANIFEST_BYTES) {
            return Err(err("", format!("larger than {MAX_MANIFEST_BYTES} bytes")));
        }
        let root: Value = toml::from_str(text).map_err(|e| err("", toml_message(&e)))?;
        parse_root(&root, allow_core)
    }

    /// Read a manifest from `reader`, refusing more than 256 KiB.
    pub fn from_reader(reader: impl Read) -> Result<Self> {
        let bytes = slopvac_fs::read_capped(reader, MAX_MANIFEST_BYTES)?;
        let text = String::from_utf8(bytes).map_err(|_| err("", "not valid UTF-8"))?;
        Self::parse(&text)
    }
}

/// A TOML table with its JSON Pointer, read under the unknown-key policy: a key outside
/// `allowed` is an error unless it starts with `x-`.
struct Obj<'a> {
    table: &'a Table,
    pointer: String,
}

impl<'a> Obj<'a> {
    fn new(value: &'a Value, pointer: String, allowed: &[&str]) -> Result<Self> {
        let table = value
            .as_table()
            .ok_or_else(|| err(&pointer, "must be a table"))?;
        if table
            .keys()
            .any(|k| !k.starts_with("x-") && !allowed.contains(&k.as_str()))
        {
            return Err(err(&pointer, "unknown key"));
        }
        Ok(Self { table, pointer })
    }

    fn at(&self, key: &str) -> String {
        format!("{}/{key}", self.pointer)
    }

    fn get(&self, key: &str) -> Option<&'a Value> {
        self.table.get(key)
    }

    fn required(&self, key: &str) -> Result<&'a Value> {
        self.get(key)
            .ok_or_else(|| err(&self.pointer, format!("missing required key `{key}`")))
    }

    fn string(&self, key: &str) -> Result<&'a str> {
        self.required(key)?
            .as_str()
            .ok_or_else(|| err(&self.at(key), "must be a string"))
    }

    fn optional_string(&self, key: &str) -> Result<Option<&'a str>> {
        self.get(key)
            .map(|v| {
                v.as_str()
                    .ok_or_else(|| err(&self.at(key), "must be a string"))
            })
            .transpose()
    }

    fn non_empty(&self, key: &str) -> Result<Option<String>> {
        match self.optional_string(key)? {
            Some("") => Err(err(&self.at(key), "must not be empty")),
            other => Ok(other.map(str::to_owned)),
        }
    }

    /// An optional array of strings, each checked by `check`, with no repeats.
    fn strings<T: Eq + Clone>(
        &self,
        key: &str,
        check: impl Fn(&str) -> std::result::Result<T, String>,
    ) -> Result<Vec<T>> {
        let Some(value) = self.get(key) else {
            return Ok(Vec::new());
        };
        let items = value
            .as_array()
            .ok_or_else(|| err(&self.at(key), "must be an array"))?;
        let mut out: Vec<T> = Vec::with_capacity(items.len());
        for (i, item) in items.iter().enumerate() {
            let at = format!("{}/{i}", self.at(key));
            let text = item.as_str().ok_or_else(|| err(&at, "must be a string"))?;
            let parsed = check(text).map_err(|m| err(&at, m))?;
            if out.contains(&parsed) {
                return Err(err(&at, "repeats an earlier item"));
            }
            out.push(parsed);
        }
        Ok(out)
    }
}

fn parse_root(value: &Value, allow_core: bool) -> Result<Manifest> {
    let root = Obj::new(
        value,
        String::new(),
        &[
            "schema_version",
            "id",
            "version",
            "slopvac_api",
            "kind",
            "description",
            "license",
            "homepage",
            "package_description",
            "package_source",
            "provides",
            "requires",
            "plugin",
        ],
    )?;
    match root.required("schema_version")?.as_integer() {
        Some(n) if n == i64::from(MANIFEST_SCHEMA_VERSION) => {}
        _ => {
            return Err(err(
                "/schema_version",
                PackMessage::ManifestSchemaVersion {
                    expected: u64::from(MANIFEST_SCHEMA_VERSION),
                }
                .to_string(),
            ));
        }
    }
    let id = parse_plugin_id(root.string("id")?).map_err(|m| err("/id", m))?;
    if id.as_str() == RESERVED_ID && !allow_core {
        return Err(err("/id", "`core` is reserved for the built-in plugin"));
    }
    let version = parse_version(root.string("version")?).map_err(|m| err("/version", m))?;
    let slopvac_api = root
        .required("slopvac_api")?
        .as_integer()
        .and_then(|n| u32::try_from(n).ok())
        .and_then(|n| ApiVersion::new(n).ok())
        .ok_or_else(api_out_of_range)?;
    let kind = match root.string("kind")? {
        "data" => PluginKind::Data,
        "code" => PluginKind::Code,
        _ => {
            return Err(err("/kind", "not a plugin kind (`data` or `code`)"));
        }
    };
    let description = root.non_empty("description")?;
    let license = root.non_empty("license")?;
    let homepage = root.non_empty("homepage")?;
    if let Some(h) = &homepage {
        check_uri(h).map_err(|m| err("/homepage", m))?;
    }
    let package_description = root.non_empty("package_description")?;
    if let Some(d) = &package_description {
        check_description(d).map_err(|m| err("/package_description", m))?;
    }
    let package_source = root.non_empty("package_source")?;
    if let Some(u) = &package_source {
        check_source(u).map_err(|m| err("/package_source", m))?;
    }
    let provides = root
        .get("provides")
        .map(|v| parse_provides(v, "/provides".to_owned()))
        .transpose()?
        .unwrap_or_default();
    let requires = parse_requires(&root)?;
    let plugin = root
        .get("plugin")
        .map(|v| parse_plugin(v, "/plugin".to_owned()))
        .transpose()?;
    match (kind, &plugin) {
        (PluginKind::Code, None) => {
            return Err(err("", "a code plugin needs a `[plugin]` table"));
        }
        (PluginKind::Data, Some(_)) => {
            return Err(err("", "a data plugin must not have a `[plugin]` table"));
        }
        _ => {}
    }
    Ok(Manifest {
        id,
        version,
        slopvac_api,
        kind,
        description,
        license,
        homepage,
        package_description,
        package_source,
        provides,
        requires,
        plugin,
    })
}

fn parse_plugin_id(s: &str) -> std::result::Result<PluginId, String> {
    PluginId::new(s).map_err(|_| {
        "not a plugin id (lowercase letters, digits and `-`, starting with a letter)".to_owned()
    })
}

/// Semantic version 2.0.0 without build metadata.
fn parse_version(s: &str) -> std::result::Result<Version, String> {
    if s.contains('+') {
        return Err("a plugin version must not carry build metadata".to_owned());
    }
    Version::parse(s).map_err(|_| "not a semantic version".to_owned())
}

/// One or more comparators: an optional operator and a version of one to three numeric parts. A
/// pre-release follows a full `MAJOR.MINOR.PATCH` only. Spaces are allowed after an operator and
/// around a comma, and nowhere else.
fn parse_requirement(s: &str) -> std::result::Result<VersionReq, String> {
    let bad = || "not a version requirement".to_owned();
    if s.starts_with(' ') || s.ends_with(' ') {
        return Err(bad());
    }
    for comparator in s.split(',') {
        let c = comparator.trim_matches(' ');
        let c = ["<=", ">=", "<", ">", "=", "^", "~"]
            .iter()
            .find_map(|op| c.strip_prefix(op))
            .unwrap_or(c)
            .trim_start_matches(' ');
        let (numbers, pre) = match c.split_once('-') {
            Some((n, p)) => (n, Some(p)),
            None => (c, None),
        };
        let parts: Vec<&str> = numbers.split('.').collect();
        let numeric = |p: &&str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
        let pre_ok = pre.is_none_or(|p| {
            parts.len() == 3
                && !p.is_empty()
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
        });
        if !(1..=3).contains(&parts.len()) || !parts.iter().all(numeric) || !pre_ok {
            return Err(bad());
        }
    }
    VersionReq::parse(s).map_err(|_| bad())
}

/// Longest `package_description`, in characters.
const MAX_DESCRIPTION_CHARS: usize = 300;
/// Longest `package_source`, in characters.
const MAX_SOURCE_CHARS: usize = 512;

/// One line of at most [`MAX_DESCRIPTION_CHARS`] characters, with no control character and no
/// line or paragraph separator.
fn check_description(s: &str) -> std::result::Result<(), String> {
    if s.chars()
        .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
    {
        return Err(PackMessage::ManifestNotOneLine.to_string());
    }
    if s.chars().count() > MAX_DESCRIPTION_CHARS {
        return Err(PackMessage::ManifestTooLong {
            max: MAX_DESCRIPTION_CHARS,
        }
        .to_string());
    }
    Ok(())
}

/// An `https` URL of at most [`MAX_SOURCE_CHARS`] characters whose authority is a host name
/// alone, with no user-info or port, as [`check_uri`] and [`host_name`] read it. The URL parser
/// then applies IDNA to the host and refuses a name that IDNA does not allow. Only this reader
/// checks IDNA: a schema pattern cannot state it.
fn check_source(s: &str) -> std::result::Result<(), String> {
    let not_https = || PackMessage::ManifestSourceNotHttps.to_string();
    check_uri(s).map_err(|_| not_https())?;
    if s.chars().count() > MAX_SOURCE_CHARS {
        return Err(PackMessage::ManifestTooLong {
            max: MAX_SOURCE_CHARS,
        }
        .to_string());
    }
    let authority = s
        .strip_prefix("https://")
        .and_then(|rest| rest.split(['/', '?', '#']).next())
        .ok_or_else(not_https)?;
    if !host_name(authority) {
        return Err(not_https());
    }
    match url::Url::parse(s) {
        Ok(url) if matches!(url.host(), Some(url::Host::Domain(_))) => Ok(()),
        _ => Err(not_https()),
    }
}

/// Whether `host` is dot-separated labels of ASCII letters, digits, `-` and non-ASCII characters
/// that are neither white space nor control. The last label starts with a letter or a non-ASCII
/// character, so the URL parser never reads the host as an IPv4 address.
fn host_name(host: &str) -> bool {
    let label_char = |c: char| {
        c.is_ascii_alphanumeric()
            || c == '-'
            || !(c.is_ascii() || c.is_whitespace() || c.is_control())
    };
    let last_starts_right = host
        .rsplit('.')
        .next()
        .and_then(|label| label.chars().next())
        .is_some_and(|c| label_char(c) && !(c.is_ascii_digit() || c == '-'));
    last_starts_right
        && host
            .split('.')
            .all(|label| !label.is_empty() && label.chars().all(label_char))
}

/// A URI with a scheme, no whitespace or control characters and no user-info.
fn check_uri(s: &str) -> std::result::Result<(), String> {
    let mut chars = s.chars();
    let scheme_ok = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars
            .by_ref()
            .find(|c| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-')))
            == Some(':');
    if !scheme_ok || s.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("not a URI".to_owned());
    }
    // A manifest is committed and printed, so it carries no credentials.
    let authority = s.split_once("//").map_or("", |(_, rest)| rest);
    let authority = authority.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        return Err("a URI must not carry user-info (credentials)".to_owned());
    }
    Ok(())
}

fn parse_provides(value: &Value, pointer: String) -> Result<Provides> {
    let obj = Obj::new(
        value,
        pointer,
        &[
            "categories",
            "styles",
            "genres",
            "terms",
            "taggers",
            "configs",
            "prime",
            "blocklists",
        ],
    )?;
    let list = |key| obj.strings(key, PluginPath::parse);
    Ok(Provides {
        categories: list("categories")?,
        styles: list("styles")?,
        genres: list("genres")?,
        terms: list("terms")?,
        taggers: list("taggers")?,
        configs: list("configs")?,
        prime: list("prime")?,
        blocklists: list("blocklists")?,
    })
}

fn parse_requires(root: &Obj<'_>) -> Result<Vec<Requirement>> {
    let Some(value) = root.get("requires") else {
        return Ok(Vec::new());
    };
    let items = value
        .as_array()
        .ok_or_else(|| err("/requires", "must be an array"))?;
    items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let obj = Obj::new(item, format!("/requires/{i}"), &["id", "version"])?;
            let id = parse_plugin_id(obj.string("id")?).map_err(|m| err(&obj.at("id"), m))?;
            let version = parse_requirement(obj.string("version")?)
                .map_err(|m| err(&obj.at("version"), m))?;
            Ok(Requirement { id, version })
        })
        .collect()
}

/// `^[a-z][a-z0-9-]*$`
fn slug(s: &str) -> std::result::Result<String, String> {
    let mut chars = s.chars();
    let ok = chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if ok {
        Ok(s.to_owned())
    } else {
        Err("not a lowercase name".to_owned())
    }
}

/// A feature name: a lowercase name, or an `x-` private extension.
fn feature(s: &str) -> std::result::Result<String, String> {
    let private = s.strip_prefix("x-").is_some_and(|r| {
        !r.is_empty()
            && r.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    });
    if private { Ok(s.to_owned()) } else { slug(s) }
}

/// `^[A-Z_][A-Z0-9_]*$`
fn env_name(s: &str) -> std::result::Result<String, String> {
    let mut chars = s.chars();
    let ok = chars
        .next()
        .is_some_and(|c| c.is_ascii_uppercase() || c == '_')
        && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
    if ok {
        Ok(s.to_owned())
    } else {
        Err("not an environment variable name".to_owned())
    }
}

/// The longest `python` request the schema takes.
const PYTHON_REQUEST_MAX: usize = 64;

/// Read `runtime` and `python`. The Python runtime needs a `python` request and a script path
/// that no interpreter option can imitate; the native runtime takes no `python`.
fn parse_runtime(obj: &Obj<'_>, command: &str) -> Result<(PluginRuntime, Option<String>)> {
    let runtime = match obj.optional_string("runtime")? {
        None | Some("native") => PluginRuntime::Native,
        Some("python") => PluginRuntime::Python,
        Some(_) => {
            return Err(err(&obj.at("runtime"), "must be `native` or `python`"));
        }
    };
    let python = obj.optional_string("python")?;
    match (runtime, python) {
        (PluginRuntime::Native, None) => {
            // Extraction compares the command with the archive's own paths byte for byte, so a
            // spelling with a `.` or an empty segment would name no file.
            if command
                .split('/')
                .any(|segment| segment.is_empty() || segment == ".")
            {
                return Err(err(
                    &obj.at("command"),
                    "a native command must not have a `.` or an empty segment. Name the file from the plugin root, such as `bin/run`.",
                ));
            }
            Ok((runtime, None))
        }
        (PluginRuntime::Native, Some(_)) => {
            Err(err(&obj.pointer, "`python` needs `runtime = \"python\"`"))
        }
        (PluginRuntime::Python, None) => Err(err(
            &obj.pointer,
            "`runtime = \"python\"` needs a `python` version request",
        )),
        (PluginRuntime::Python, Some(request)) => {
            if request.len() > PYTHON_REQUEST_MAX || request.chars().any(char::is_whitespace) {
                return Err(err(
                    &obj.at("python"),
                    "must be at most 64 characters with no whitespace",
                ));
            }
            parse_requirement(request).map_err(|m| err(&obj.at("python"), m))?;
            PluginPath::parse(command).map_err(|m| err(&obj.at("command"), m))?;
            if command.starts_with('-') {
                return Err(err(
                    &obj.at("command"),
                    "a script path must not start with a dash",
                ));
            }
            Ok((runtime, Some(request.to_owned())))
        }
    }
}

/// The claim key that a hook of `kind` must list, if any: `tags` for a tagger, `suffixes` for
/// an extractor and `harnesses` for a recipe (plugin-protocol.md, section 4.3).
fn claim_key(kind: Option<&str>) -> Option<&'static str> {
    match kind? {
        TAGGER_KIND => Some("tags"),
        EXTRACTOR_KIND => Some("suffixes"),
        RECIPE_KIND => Some("harnesses"),
        _ => None,
    }
}

/// Whether `s` is a file suffix an extractor hook may claim: a dot, then lowercase ASCII letters
/// and digits in one or more dot-separated segments, at most 32 bytes. The `[hooks.extractors]`
/// keys of the config take the same form.
fn is_suffix(s: &str) -> bool {
    s.len() <= 32
        && s.strip_prefix('.').is_some_and(|rest| {
            rest.split('.').all(|segment| {
                !segment.is_empty()
                    && segment
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            })
        })
}

/// Whether `s` is a lowercase name, as [`slug`] accepts.
fn is_claim_slug(s: &str) -> bool {
    slug(s).is_ok()
}

/// The claim list `key` of the hook `h`: a nonempty array of distinct strings, each of the form
/// `check` accepts, else the reason `form`.
fn claim_list(h: &Obj<'_>, key: &str, check: fn(&str) -> bool, form: &str) -> Result<Vec<String>> {
    let list = h
        .required(key)?
        .as_array()
        .ok_or_else(|| err(&h.at(key), "must be an array"))?;
    if list.is_empty() {
        return Err(err(&h.at(key), "must list at least one value"));
    }
    let mut out: Vec<String> = Vec::with_capacity(list.len());
    for (i, item) in list.iter().enumerate() {
        let at = format!("{}/{i}", h.at(key));
        let text = item.as_str().ok_or_else(|| err(&at, "must be a string"))?;
        if !check(text) {
            return Err(err(&at, form));
        }
        out.push(text.to_owned());
    }
    let unique: std::collections::BTreeSet<&str> = out.iter().map(String::as_str).collect();
    if unique.len() != out.len() {
        return Err(err(&h.at(key), "lists a value more than once"));
    }
    Ok(out)
}

/// One `[[plugin.hooks]]` entry at `pointer`. Only a `binary-extractor` hook takes `formats`,
/// and it must: the protocol's `HookDecl` requires the list for that kind, and the manifest
/// closes every hook entry, so the key is unknown on any other kind. In the same way a `tagger`
/// hook must list `tags`, an `extractor` hook `suffixes` and a `recipe` hook `harnesses`, and
/// no other kind takes those keys (plugin-protocol.md, section 4.3).
fn parse_hook(hook: &Value, pointer: String) -> Result<HookDecl> {
    let kind_name = hook.get("kind").and_then(Value::as_str);
    let binary = kind_name == Some(BINARY_EXTRACTOR_KIND);
    let claim = claim_key(kind_name);
    let allowed: &[&str] = match (binary, claim) {
        (true, _) => &["kind", "id", "formats"],
        (false, Some("tags")) => &["kind", "id", "tags"],
        (false, Some("suffixes")) => &["kind", "id", "suffixes"],
        (false, Some(_)) => &["kind", "id", "harnesses"],
        (false, None) => &["kind", "id"],
    };
    let h = Obj::new(hook, pointer, allowed)?;
    let kind = slug(h.string("kind")?).map_err(|m| err(&h.at("kind"), m))?;
    let id = slug(h.string("id")?).map_err(|m| err(&h.at("id"), m))?;
    let formats = if binary {
        let list = h
            .required("formats")?
            .as_array()
            .ok_or_else(|| err(&h.at("formats"), "must be an array"))?;
        if list.is_empty() {
            return Err(err(&h.at("formats"), "must list at least one format"));
        }
        let mut formats: Vec<String> = Vec::with_capacity(list.len());
        for (i, item) in list.iter().enumerate() {
            let at = format!("{}/{i}", h.at("formats"));
            let text = item.as_str().ok_or_else(|| err(&at, "must be a string"))?;
            formats.push(binary_format(text).map_err(|m| err(&at, m))?);
        }
        // The schema states uniqueness on the whole list (`uniqueItems`), so a repeat is
        // reported there, after every item is known to be a listed format.
        let unique: std::collections::BTreeSet<&str> = formats.iter().map(String::as_str).collect();
        if unique.len() != formats.len() {
            return Err(err(&h.at("formats"), "lists a format more than once"));
        }
        formats
    } else {
        Vec::new()
    };
    let mut decl = HookDecl {
        formats,
        ..HookDecl::new(kind, id)
    };
    match claim {
        Some("tags") => decl.tags = claim_list(&h, "tags", is_claim_slug, "not a lowercase name")?,
        Some("suffixes") => {
            decl.suffixes = claim_list(
                &h,
                "suffixes",
                is_suffix,
                "must be a dot and lowercase letters or digits, at most 32 bytes",
            )?;
        }
        Some(_) => {
            decl.harnesses = claim_list(&h, "harnesses", is_claim_slug, "not a lowercase name")?;
        }
        None => {}
    }
    Ok(decl)
}

/// A format id from [`BINARY_FORMATS`].
fn binary_format(s: &str) -> std::result::Result<String, String> {
    if BINARY_FORMATS.contains(&s) {
        Ok(s.to_owned())
    } else {
        Err("not a binary format that this slopvac reads".to_owned())
    }
}

fn parse_plugin(value: &Value, pointer: String) -> Result<PluginTable> {
    let obj = Obj::new(
        value,
        pointer,
        &[
            "command", "runtime", "python", "args", "env", "network", "hooks", "features",
        ],
    )?;
    let command = obj.string("command")?;
    if command.is_empty() {
        return Err(err(&obj.at("command"), "must not be empty"));
    }
    let (runtime, python) = parse_runtime(&obj, command)?;
    let network = obj
        .required("network")?
        .as_bool()
        .ok_or_else(|| err(&obj.at("network"), "must be true or false"))?;
    let hooks_value = obj.required("hooks")?;
    let features_value = obj.required("features")?;
    let args = match obj.get("args") {
        None => Vec::new(),
        Some(v) => v
            .as_array()
            .ok_or_else(|| err(&obj.at("args"), "must be an array"))?
            .iter()
            .enumerate()
            .map(|(i, a)| {
                a.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| err(&format!("{}/{i}", obj.at("args")), "must be a string"))
            })
            .collect::<Result<_>>()?,
    };
    let env = obj.strings("env", env_name)?;
    let hooks = hooks_value
        .as_array()
        .ok_or_else(|| err(&obj.at("hooks"), "must be an array"))?
        .iter()
        .enumerate()
        .map(|(i, hook)| parse_hook(hook, format!("{}/{i}", obj.at("hooks"))))
        .collect::<Result<Vec<_>>>()?;
    // A bare `setup <harness>` must name one recipe, so no two recipe hooks of one plugin claim
    // the same harness (plugin-protocol.md, section 4.3).
    let mut harnesses = std::collections::BTreeSet::new();
    for (i, hook) in hooks.iter().enumerate() {
        if let Some(harness) = hook
            .harnesses
            .iter()
            .find(|h| !harnesses.insert(h.as_str()))
        {
            return Err(ManifestError::HarnessCollision {
                pointer: format!("{}/{i}/harnesses", obj.at("hooks")),
                harness: harness.clone(),
                hooks: hooks
                    .iter()
                    .filter(|h| h.harnesses.contains(harness))
                    .map(|h| h.id.clone())
                    .collect(),
            });
        }
    }
    let features = Obj::new(
        features_value,
        obj.at("features"),
        &["required", "optional"],
    )?;
    features.required("required")?;
    features.required("optional")?;
    Ok(PluginTable {
        command: command.to_owned(),
        runtime,
        python,
        args,
        env,
        network,
        hooks,
        features_required: features.strings("required", feature)?,
        features_optional: features.strings("optional", feature)?,
    })
}
