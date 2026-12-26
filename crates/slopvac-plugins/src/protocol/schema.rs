//! The published schema of the plugin protocol, `schemas/v3/plugin-protocol.schema.json`.
//!
//! The wire types of the host derive their definitions: the lifecycle types in
//! [`protocol`](super), the hook types in [`hooks`](crate::hooks) and the request types in
//! `requests`. This module holds what no host type describes yet: the shapes of replies that
//! the host reads field by field, the binary extractor shapes, and the small helper schemas that
//! combine them (a batch, a per-document entry, the response dispatch). [`METHODS`] is the one
//! table of methods. The `Call` definition and the result definitions come from it.
//!
//! No object here sets `additionalProperties` to false: a reader ignores unknown fields, and keys
//! with the prefix `x-` carry no meaning.

use std::borrow::Cow;
use std::marker::PhantomData;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde_json::{Map, Value};
use slopvac_model::{
    ContextTag, KEBAB, OriginKind, SLUG, SchemaVersion, absent_not_null as absent,
};

use super::requests::{
    CancelParams, CompleteParams, ExtractParams, FixParams, InitializeParams, JsonRpc,
    RecipeParams, RenderParams, RequestId, ScoreParams, TagParams,
};
use super::{InitializeResult, PluginDeclaration, method, text};
use crate::hooks::{Document, Finding, FixEdit, RecipeFile, Rendered, Segment, Tag};

/// The base64 form of a binary document: standard alphabet, padding, no line breaks.
const BASE64: &str = r"^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?(?![\s\S])";
/// A container part or locator: 1 to 1024 characters with no control or bidirectional-control
/// character.
const PART: &str =
    r"^[^\u0000-\u001F\u007F-\u009F\u061C\u200E\u200F\u202A-\u202E\u2066-\u2069]{1,1024}(?![\s\S])";
/// A feature name: a slug, or a private extension with the prefix `x-`. The text is the
/// published string, byte for byte. Its two alternatives are not in the pattern subset, so
/// `patterns.rs` lists it as pending.
const FEATURE_NAME: &str = r"^[a-z][a-z0-9-]*(?![\s\S])|^x-[a-z0-9-]+(?![\s\S])";
/// The largest integer a JSON number carries without loss.
const MAX_SAFE: u64 = crate::host::MAX_REQUEST_ID;
/// The longest `media_type`, parameters such as `; charset=utf-8` included. RFC 6838 bounds
/// the type and the subtype, not the parameters, so the cap is the bound that `part` uses.
/// `slopvac_extract::MAX_MEDIA_TYPE_CHARS` holds the same number; a contract test pins the match.
const MEDIA_TYPE_MAX: u32 = 1024;
/// The longest segment `role`: a slug such as `body` or `comment`, so 64 leaves room for a
/// compound name. `slopvac_extract::MAX_ROLE_CHARS` holds the same number.
const ROLE_MAX: u32 = 64;

// ---- transforms

pub(crate) use slopvac_plugin::schema::{bare_entry, bare_fields};

/// Remove `name` from `required`.
fn optional(schema: &mut Schema, name: &str) {
    if let Some(Value::Array(required)) = schema.get_mut("required") {
        required.retain(|member| member != name);
    }
    if schema
        .get("required")
        .and_then(Value::as_array)
        .is_some_and(Vec::is_empty)
    {
        schema.remove("required");
    }
}

/// `minProtocolVersion` defaults to 1, so a message may leave it out.
pub(crate) fn min_version_is_optional(schema: &mut Schema) {
    optional(schema, "minProtocolVersion");
}

/// `options` defaults to an empty object, so a message may leave it out.
pub(crate) fn options_are_optional(schema: &mut Schema) {
    optional(schema, "options");
}

/// Describe `requiresNetwork`, the one member of the `initialize` reply that the schema
/// describes on its own.
pub(crate) fn network_note(schema: &mut Schema) {
    if let Some(Value::Object(properties)) = schema.get_mut("properties")
        && let Some(Value::Object(member)) = properties.get_mut("requiresNetwork")
    {
        member.insert("description".into(), text::REQUIRES_NETWORK.into());
    }
}

// ---- names and values

/// Hook point name. The kind is open, so the schema fixes only its form.
#[derive(JsonSchema)]
#[schemars(
    rename = "HookKind",
    description = text::HOOK_KIND,
    with = "String",
    extend("pattern" = SLUG)
)]
pub(crate) struct HookKindSchema;

/// Plugin-local hook identifier.
#[derive(JsonSchema)]
#[schemars(
    rename = "HookId",
    description = text::HOOK_ID,
    with = "String",
    extend("pattern" = SLUG)
)]
pub(crate) struct HookIdSchema;

/// Optional capability name.
#[derive(JsonSchema)]
#[schemars(
    rename = "FeatureName",
    description = text::FEATURE_NAME,
    with = "String",
    extend("pattern" = FEATURE_NAME)
)]
pub(crate) struct FeatureNameSchema;

/// Protocol version: an integer from 1, with no upper bound. It is not the plugin API version,
/// whose range stops at the `u32` maximum.
pub(crate) struct ProtocolVersion;

impl JsonSchema for ProtocolVersion {
    fn schema_name() -> Cow<'static, str> {
        "ProtocolVersion".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "description": text::PROTOCOL_VERSION,
            "type": "integer",
            "minimum": 1,
        })
    }
}

/// Any JSON value: the schema of `result`, whose shape depends on the method.
struct Anything;

impl JsonSchema for Anything {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "Anything".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({})
    }
}

/// A JSON object with no further rule.
pub(crate) struct ObjectSchema;

impl JsonSchema for ObjectSchema {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "ObjectSchema".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({"type": "object"})
    }
}

/// The part of a lint report that the protocol checks: its schema version. The lint report
/// schema owns the rest.
#[derive(JsonSchema)]
#[schemars(inline, transform = bare_entry)]
#[expect(
    dead_code,
    reason = "schema only: the derive reads the fields and no code reads a value"
)]
pub(crate) struct ReportStub {
    schema_version: SchemaVersion,
}

/// A request id, or `null` when the sender could not read the id of the request.
struct NullableId;

impl JsonSchema for NullableId {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "NullableId".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let id = generator.subschema_for::<RequestId>();
        json_schema!({"oneOf": [id, {"type": "null"}]})
    }
}

// ---- arrays

/// An array of unique `T`.
pub(crate) struct UniqueItems<T>(PhantomData<T>);

impl<T: JsonSchema> JsonSchema for UniqueItems<T> {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        format!("UniqueItems_{}", T::schema_name()).into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let items = generator.subschema_for::<T>();
        json_schema!({"type": "array", "items": items, "uniqueItems": true})
    }
}

/// An array of at least one `T`.
pub(crate) struct MinOne<T>(PhantomData<T>);

impl<T: JsonSchema> JsonSchema for MinOne<T> {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        format!("MinOne_{}", T::schema_name()).into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let items = generator.subschema_for::<T>();
        json_schema!({"type": "array", "items": items, "minItems": 1})
    }
}

/// An array of at least one unique `T`: a batch.
struct Batch<T>(PhantomData<T>);

impl<T: JsonSchema> JsonSchema for Batch<T> {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        format!("Batch_{}", T::schema_name()).into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let items = generator.subschema_for::<T>();
        json_schema!({"type": "array", "items": items, "minItems": 1, "uniqueItems": true})
    }
}

/// The batch of documents of one request.
pub(crate) struct Documents;

impl JsonSchema for Documents {
    fn schema_name() -> Cow<'static, str> {
        "Documents".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let items = generator.subschema_for::<Document>();
        json_schema!({
            "description": text::DOCUMENTS,
            "type": "array",
            "items": items,
            "minItems": 1,
            "uniqueItems": true
        })
    }
}

/// An object that must satisfy `B` and the members of `E`, as one entry of a `results` or
/// `documents` array.
pub(crate) struct Over<B, E>(PhantomData<(B, E)>);

impl<B: JsonSchema, E: JsonSchema> JsonSchema for Over<B, E> {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        format!("Over_{}_{}", B::schema_name(), E::schema_name()).into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let base = generator.subschema_for::<B>();
        let extra = E::json_schema(generator);
        json_schema!({"allOf": [base, extra]})
    }
}

// ---- errors and responses

/// An error object.
#[derive(JsonSchema)]
#[schemars(rename = "ErrorObject", description = text::ERROR_OBJECT, transform = bare_fields)]
#[expect(
    dead_code,
    reason = "schema only: the derive reads the fields and no code reads a value"
)]
pub(crate) struct ErrorObjectShape {
    /// The JSON-RPC code.
    #[schemars(range(min = -9_007_199_254_740_991_i64, max = 9_007_199_254_740_991_i64))]
    code: i64,
    /// A short message.
    message: String,
    /// The stable code.
    data: ErrorData,
}

/// The `data` of an error: the stable code. The other members belong to single codes.
#[derive(JsonSchema)]
#[schemars(inline, transform = bare_entry)]
#[expect(
    dead_code,
    reason = "schema only: the derive reads the fields and no code reads a value"
)]
struct ErrorData {
    /// The kebab-case code. A reader accepts a code it does not know.
    #[schemars(extend("pattern" = KEBAB))]
    slopvac_code: String,
}

/// Fields shared by every per-document result.
#[derive(JsonSchema)]
#[schemars(rename = "DocumentResult", description = text::DOCUMENT_RESULT, transform = bare_fields)]
#[expect(
    dead_code,
    reason = "schema only: the derive reads the fields and no code reads a value"
)]
pub(crate) struct DocumentResultShape {
    /// Echo of a document id.
    #[schemars(length(min = 1))]
    document: String,
    /// Set when only this document failed.
    #[schemars(transform = absent)]
    error: Option<ErrorObjectShape>,
}

/// A response that carries an error.
#[derive(JsonSchema)]
#[schemars(
    rename = "ErrorResponse",
    description = text::ERROR_RESPONSE,
    transform = bare_fields,
    extend("not" = {"required": ["result"]})
)]
#[expect(
    dead_code,
    reason = "schema only: the derive reads the fields and no code reads a value"
)]
struct ErrorResponseShape {
    jsonrpc: JsonRpc,
    id: NullableId,
    error: ErrorObjectShape,
}

/// A response that carries a result.
#[derive(JsonSchema)]
#[schemars(
    rename = "SuccessResponse",
    description = text::SUCCESS_RESPONSE,
    transform = bare_fields,
    extend("not" = {"required": ["error"]})
)]
#[expect(
    dead_code,
    reason = "schema only: the derive reads the fields and no code reads a value"
)]
struct SuccessResponseShape {
    jsonrpc: JsonRpc,
    id: RequestId,
    result: Anything,
}

/// A success or an error response.
struct Response;

impl JsonSchema for Response {
    fn schema_name() -> Cow<'static, str> {
        "Response".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let error = generator.subschema_for::<ErrorResponseShape>();
        let success = generator.subschema_for::<SuccessResponseShape>();
        json_schema!({
            "description": text::RESPONSE,
            "if": {"required": ["error"]},
            "then": error,
            "else": success
        })
    }
}

// ---- hook results

/// The tags of one document.
#[derive(JsonSchema)]
#[schemars(inline, transform = bare_entry)]
#[expect(
    dead_code,
    reason = "schema only: the derive reads the fields and no code reads a value"
)]
struct TagEntry {
    #[schemars(transform = absent)]
    tags: Option<Vec<Tag>>,
}

/// The segments of one document.
#[derive(JsonSchema)]
#[schemars(inline, transform = bare_entry)]
#[expect(
    dead_code,
    reason = "schema only: the derive reads the fields and no code reads a value"
)]
struct SegmentEntry {
    #[schemars(transform = absent)]
    segments: Option<Vec<Segment>>,
}

/// The edits for one document.
#[derive(JsonSchema)]
#[schemars(inline, transform = bare_entry)]
#[expect(
    dead_code,
    reason = "schema only: the derive reads the fields and no code reads a value"
)]
struct EditEntry {
    #[schemars(transform = absent)]
    edits: Option<Vec<FixEdit>>,
}

/// The score of one document.
#[derive(JsonSchema)]
#[schemars(inline, transform = bare_entry)]
#[expect(
    dead_code,
    reason = "schema only: the derive reads the fields and no code reads a value"
)]
struct ScoreEntry {
    #[schemars(transform = absent, extend("minimum" = 0))]
    score: Option<f64>,
}

/// The findings that come with a document sent to a fixer or a scorer.
#[derive(JsonSchema)]
#[schemars(inline, transform = bare_entry)]
#[expect(
    dead_code,
    reason = "schema only: the derive reads the fields and no code reads a value"
)]
pub(crate) struct FindingsEntry {
    findings: Vec<Finding>,
}

/// The reply to `tagger/tag`.
#[derive(JsonSchema)]
#[schemars(rename = "TagResult", description = text::TAG_RESULT, transform = bare_fields)]
#[expect(
    dead_code,
    reason = "schema only: the derive reads the fields and no code reads a value"
)]
struct TagResultShape {
    results: Vec<Over<DocumentResultShape, TagEntry>>,
}

/// The reply to `extractor/extract`.
#[derive(JsonSchema)]
#[schemars(rename = "ExtractResult", description = text::EXTRACT_RESULT, transform = bare_fields)]
#[expect(
    dead_code,
    reason = "schema only: the derive reads the fields and no code reads a value"
)]
struct ExtractResultShape {
    results: Vec<Over<DocumentResultShape, SegmentEntry>>,
}

/// The reply to `fixer/fix`.
#[derive(JsonSchema)]
#[schemars(rename = "FixResult", description = text::FIX_RESULT, transform = bare_fields)]
#[expect(
    dead_code,
    reason = "schema only: the derive reads the fields and no code reads a value"
)]
struct FixResultShape {
    results: Vec<Over<DocumentResultShape, EditEntry>>,
}

/// The reply to `scorer/score`.
#[derive(JsonSchema)]
#[schemars(rename = "ScoreResult", description = text::SCORE_RESULT, transform = bare_fields)]
#[expect(
    dead_code,
    reason = "schema only: the derive reads the fields and no code reads a value"
)]
struct ScoreResultShape {
    results: Vec<Over<DocumentResultShape, ScoreEntry>>,
}

/// One answer of a provider: a text and a model, or an error.
#[derive(JsonSchema)]
#[schemars(
    inline,
    transform = bare_entry,
    extend("if" = {"not": {"required": ["error"]}}, "then" = {"required": ["text", "model"]})
)]
#[expect(
    dead_code,
    reason = "schema only: the derive reads the fields and no code reads a value"
)]
struct CompleteEntry {
    #[schemars(length(min = 1))]
    item: String,
    #[schemars(transform = absent)]
    text: Option<String>,
    #[schemars(length(min = 1), transform = absent)]
    model: Option<String>,
    #[schemars(transform = absent)]
    error: Option<ErrorObjectShape>,
}

/// The reply to `provider/complete`.
#[derive(JsonSchema)]
#[schemars(rename = "CompleteResult", description = text::COMPLETE_RESULT, transform = bare_fields)]
#[expect(
    dead_code,
    reason = "schema only: the derive reads the fields and no code reads a value"
)]
struct CompleteResultShape {
    results: Vec<CompleteEntry>,
}

/// The reply to `recipe/plan`.
#[derive(JsonSchema)]
#[schemars(rename = "RecipeResult", description = text::RECIPE_RESULT, transform = bare_fields)]
#[expect(
    dead_code,
    reason = "schema only: the derive reads the fields and no code reads a value"
)]
struct RecipeResultShape {
    files: Vec<RecipeFile>,
}

// ---- binary extractors

/// Format ids of binary documents.
#[derive(JsonSchema)]
#[schemars(
    rename = "BinaryFormat",
    description = text::BINARY_FORMAT,
    rename_all = "kebab-case",
    extend("x-slopvac-extensible" = true)
)]
#[expect(
    dead_code,
    reason = "schema only: the derive reads the variants and no code builds one"
)]
enum BinaryFormat {
    Docx,
    Docm,
    Dotx,
    Dotm,
    Pptx,
    Pptm,
    Ppsx,
    Ppsm,
    Potx,
    Potm,
    Xlsx,
    Xlsm,
    Xltx,
    Xltm,
    Odt,
    Odp,
    Ods,
    DrawioPng,
    ExcalidrawPng,
    PlantumlPng,
}

/// Budgets that an `extract-budget` error names.
#[derive(JsonSchema)]
#[schemars(
    rename = "BinaryBudget",
    description = text::BINARY_BUDGET,
    rename_all = "kebab-case",
    extend("x-slopvac-extensible" = true)
)]
#[expect(
    dead_code,
    reason = "schema only: the derive reads the variants and no code builds one"
)]
enum BinaryBudget {
    Segments,
    Part,
    Locator,
    Text,
    InFlight,
}

/// Why a binary extractor declines a document. The set is closed.
#[derive(JsonSchema)]
#[schemars(
    rename = "BinaryDeclineReason",
    description = text::BINARY_DECLINE_REASON,
    rename_all = "kebab-case"
)]
#[expect(
    dead_code,
    reason = "schema only: the derive reads the variants and no code builds one"
)]
enum BinaryDeclineReason {
    UnknownFormat,
    VariantUnsupported,
}

/// One binary document of a batch.
#[derive(JsonSchema)]
#[schemars(rename = "BinaryDocument", description = text::BINARY_DOCUMENT, transform = bare_fields)]
#[expect(
    dead_code,
    reason = "schema only: the derive reads the fields and no code reads a value"
)]
struct BinaryDocument {
    #[schemars(length(min = 1))]
    id: String,
    format: BinaryFormat,
    #[schemars(length(max = MEDIA_TYPE_MAX), transform = absent)]
    media_type: Option<String>,
    #[schemars(range(max = MAX_SAFE))]
    byte_length: u64,
    #[schemars(extend("pattern" = BASE64))]
    bytes: String,
    #[schemars(
        transform = absent,
        extend("pattern" = crate::hooks::RELATIVE_PATH_PATTERN)
    )]
    path: Option<String>,
}

/// A byte range inside a binary document.
#[derive(JsonSchema)]
#[schemars(rename = "BinarySpan", description = text::BINARY_SPAN, transform = bare_fields)]
#[expect(
    dead_code,
    reason = "schema only: the derive reads the fields and no code reads a value"
)]
struct BinarySpan {
    #[schemars(range(max = MAX_SAFE))]
    start: u64,
    #[schemars(range(max = MAX_SAFE))]
    end: u64,
}

/// A region of prose that a binary extractor returns.
#[derive(JsonSchema)]
#[schemars(rename = "BinarySegment", description = text::BINARY_SEGMENT, transform = bare_fields)]
#[expect(
    dead_code,
    reason = "schema only: the derive reads the fields and no code reads a value"
)]
struct BinarySegment {
    #[schemars(extend("pattern" = PART))]
    part: String,
    #[schemars(extend("pattern" = PART))]
    locator: String,
    span: BinarySpan,
    #[schemars(length(min = 1))]
    text: String,
    context: ContextTag,
    #[schemars(length(max = ROLE_MAX), extend("pattern" = SLUG))]
    role: String,
    #[schemars(transform = absent)]
    kind: Option<OriginKind>,
}

/// Content that a binary extractor skipped.
#[derive(JsonSchema)]
#[schemars(
    rename = "BinaryUnsupported",
    description = text::BINARY_UNSUPPORTED,
    transform = bare_fields
)]
#[expect(
    dead_code,
    reason = "schema only: the derive reads the fields and no code reads a value"
)]
struct BinaryUnsupported {
    #[schemars(extend("pattern" = PART))]
    part: String,
    #[schemars(transform = absent, extend("pattern" = PART))]
    locator: Option<String>,
    #[schemars(length(min = 1, max = MEDIA_TYPE_MAX), transform = absent)]
    media_type: Option<String>,
}

/// The params of `binary-extractor/extract`.
#[derive(JsonSchema)]
#[schemars(
    rename = "BinaryExtractParams",
    description = text::BINARY_EXTRACT_PARAMS,
    transform = bare_fields
)]
#[expect(
    dead_code,
    reason = "schema only: the derive reads the fields and no code reads a value"
)]
struct BinaryExtractParams {
    extractor: HookIdSchema,
    documents: Batch<BinaryDocument>,
}

/// The result of one binary document: an outcome with segments, or an error. The rules that tie
/// the outcome, the segments and the error codes together are conditionals that a derive cannot
/// say.
struct BinaryEntry;

impl JsonSchema for BinaryEntry {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "BinaryEntry".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let base = generator.subschema_for::<DocumentResultShape>();
        let segment = generator.subschema_for::<BinarySegment>();
        let unsupported = generator.subschema_for::<BinaryUnsupported>();
        let budget = generator.subschema_for::<BinaryBudget>();
        let reason = generator.subschema_for::<BinaryDeclineReason>();
        let code = |name: &str| {
            Value::from(json_schema!({
                "properties": {"error": {
                    "properties": {"data": {
                        "properties": {"slopvac_code": {"const": name}},
                        "required": ["slopvac_code"]
                    }},
                    "required": ["data"]
                }},
                "required": ["error"]
            }))
        };
        let outcome = |condition: Value| {
            Value::from(
                json_schema!({"properties": {"outcome": condition}, "required": ["outcome"]}),
            )
        };
        let detail = |members: Value, required: &[&str]| {
            Value::from(
                json_schema!({"properties": {"error": {"properties": {"data": {
                    "properties": members,
                    "required": required
                }}}}}),
            )
        };
        json_schema!({"allOf": [base, {
            "type": "object",
            "properties": {
                "outcome": {"enum": ["extracted", "empty", "no-source"]},
                "segments": {"type": "array", "items": segment},
                "unsupported": {"type": "array", "items": unsupported, "minItems": 1}
            },
            "oneOf": [
                {"required": ["outcome"], "not": {"required": ["error"]}},
                {
                    "required": ["error"],
                    "not": {"anyOf": [
                        {"required": ["outcome"]},
                        {"required": ["segments"]},
                        {"required": ["unsupported"]}
                    ]}
                }
            ],
            "allOf": [
                {
                    "if": outcome(Value::from(json_schema!({"const": "extracted"}))),
                    "then": {"properties": {"segments": {"minItems": 1}}, "required": ["segments"]}
                },
                {
                    "if": outcome(Value::from(json_schema!({"enum": ["empty", "no-source"]}))),
                    "then": {"properties": {"segments": {"maxItems": 0}}}
                },
                {
                    "if": outcome(Value::from(json_schema!({"const": "no-source"}))),
                    "then": {"properties": {"unsupported": {"maxItems": 0}}}
                },
                {
                    "if": code(crate::error_codes::EXTRACT_BUDGET),
                    "then": detail(
                        Value::from(json_schema!({
                            "budget": budget,
                            "limit": {"type": "integer", "minimum": 0, "maximum": MAX_SAFE}
                        })),
                        &["budget", "limit"],
                    )
                },
                {
                    "if": code(crate::error_codes::BINARY_INPUT_DECLINED),
                    "then": detail(Value::from(json_schema!({"reason": reason})), &["reason"])
                },
                {
                    "properties": {"error": {"properties": {"data": {"properties": {
                        "slopvac_code": {"not": {"const": crate::error_codes::EXTRACT_UNSUPPORTED}}
                    }}}}}
                }
            ]
        }]})
    }
}

/// The reply to `binary-extractor/extract`.
#[derive(JsonSchema)]
#[schemars(
    rename = "BinaryExtractResult",
    description = text::BINARY_EXTRACT_RESULT,
    transform = bare_fields
)]
#[expect(
    dead_code,
    reason = "schema only: the derive reads the fields and no code reads a value"
)]
struct BinaryExtractResultShape {
    results: Vec<BinaryEntry>,
}

// ---- methods

/// Whether a method has an id and gets a reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// It has an id and gets one reply.
    Request,
    /// It has no id and gets no reply.
    Notification,
}

/// A type that a method names, by the call that defines it.
#[derive(Clone, Copy)]
pub(crate) struct TypeRef {
    /// Define the type in a generator and return the reference to it.
    pub(crate) define: fn(&mut SchemaGenerator) -> Schema,
}

impl TypeRef {
    /// A reference to the definition of `T`.
    pub(crate) const fn of<T: JsonSchema>() -> Self {
        Self {
            define: define::<T>,
        }
    }
}

fn define<T: JsonSchema>(generator: &mut SchemaGenerator) -> Schema {
    generator.subschema_for::<T>()
}

/// One method of the protocol.
#[derive(Clone, Copy)]
pub(crate) struct Method {
    /// The method name on the wire.
    pub(crate) name: &'static str,
    /// Request or notification.
    pub(crate) kind: Kind,
    /// The params, when the method names any.
    pub(crate) params: Option<TypeRef>,
    /// The result of a request, when the schema describes it.
    pub(crate) result: Option<TypeRef>,
    /// What a hook method is for, as the method table of plugin-protocol.md section 5.1 says.
    /// `None` for a lifecycle method, which the table does not list.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "read by the section 5.1 drift test only")
    )]
    pub(crate) purpose: Option<&'static str>,
}

impl Method {
    const fn request(name: &'static str, params: Option<TypeRef>, result: Option<TypeRef>) -> Self {
        Self {
            name,
            kind: Kind::Request,
            params,
            result,
            purpose: None,
        }
    }

    /// The request of one hook kind. Its params and result are always defined.
    const fn hook(
        name: &'static str,
        params: TypeRef,
        result: TypeRef,
        purpose: &'static str,
    ) -> Self {
        Self {
            name,
            kind: Kind::Request,
            params: Some(params),
            result: Some(result),
            purpose: Some(purpose),
        }
    }

    const fn notification(name: &'static str, params: Option<TypeRef>) -> Self {
        Self {
            name,
            kind: Kind::Notification,
            params,
            result: None,
            purpose: None,
        }
    }

    /// The rule that a message with this method name must meet.
    fn case(&self, generator: &mut SchemaGenerator) -> Value {
        let mut properties = Map::new();
        let mut required = Vec::new();
        if self.kind == Kind::Request {
            properties.insert(
                "id".into(),
                generator.subschema_for::<RequestId>().to_value(),
            );
            required.push("id");
        }
        if let Some(params) = self.params {
            properties.insert("params".into(), (params.define)(generator).to_value());
            required.push("params");
        }
        let mut then = Map::new();
        if !properties.is_empty() {
            then.insert("properties".into(), Value::Object(properties));
            then.insert("required".into(), Value::from(required));
        }
        if self.kind == Kind::Notification {
            then.insert(
                "not".into(),
                Value::from(json_schema!({"required": ["id"]})),
            );
        }
        Value::from(json_schema!({
            "if": {"properties": {"method": {"const": self.name}}},
            "then": then
        }))
    }
}

/// Every method of protocol v1, in the order of the document. The `Call` definition, the
/// definitions of the params and the definitions of the results all come from this table, and so
/// does the method table of plugin-protocol.md section 5.1, which a drift test checks.
pub(crate) const METHODS: &[Method] = &[
    Method::request(
        method::INITIALIZE,
        Some(TypeRef::of::<InitializeParams<'static>>()),
        Some(TypeRef::of::<InitializeResult>()),
    ),
    Method::notification(method::INITIALIZED, None),
    Method::request(method::SHUTDOWN, None, None),
    Method::notification(method::EXIT, None),
    Method::notification(method::CANCEL_REQUEST, Some(TypeRef::of::<CancelParams>())),
    Method::hook(
        method::TAGGER_TAG,
        TypeRef::of::<TagParams<'static, Document>>(),
        TypeRef::of::<TagResultShape>(),
        "Context tags with a span, a confidence and evidence.",
    ),
    Method::hook(
        method::EXTRACTOR_EXTRACT,
        TypeRef::of::<ExtractParams<'static, Document>>(),
        TypeRef::of::<ExtractResultShape>(),
        "Split a format such as AsciiDoc into prose segments.",
    ),
    Method::hook(
        method::REPORTER_RENDER,
        TypeRef::of::<RenderParams<'static>>(),
        TypeRef::of::<Rendered>(),
        "Render one lint report as text.",
    ),
    Method::hook(
        method::FIXER_FIX,
        TypeRef::of::<FixParams<'static, Document>>(),
        TypeRef::of::<FixResultShape>(),
        "Propose edits for findings.",
    ),
    Method::hook(
        method::SCORER_SCORE,
        TypeRef::of::<ScoreParams<'static, Document>>(),
        TypeRef::of::<ScoreResultShape>(),
        "Compute a score per document.",
    ),
    Method::hook(
        method::PROVIDER_COMPLETE,
        TypeRef::of::<CompleteParams<'static>>(),
        TypeRef::of::<CompleteResultShape>(),
        "Ask a model for a review.",
    ),
    Method::hook(
        method::RECIPE_PLAN,
        TypeRef::of::<RecipeParams<'static>>(),
        TypeRef::of::<RecipeResultShape>(),
        "Plan the files that set up an agent harness.",
    ),
    Method::hook(
        method::BINARY_EXTRACTOR_EXTRACT,
        TypeRef::of::<BinaryExtractParams>(),
        TypeRef::of::<BinaryExtractResultShape>(),
        "Read prose out of a binary file such as a docx file or a draw.io PNG (section 5.5).",
    ),
];

/// The members of a hook declaration.
#[derive(JsonSchema)]
#[schemars(rename = "HookDecl", description = text::HOOK_DECL, transform = bare_fields)]
#[expect(
    dead_code,
    reason = "schema only: the derive reads the fields and no code reads a value"
)]
struct HookDeclFields {
    kind: HookKindSchema,
    id: HookIdSchema,
}

/// The schema of a hook declaration: its members, and the rule that a binary extractor lists the
/// formats it reads. The rule refers to `BinaryFormat` through the generator, so a document that
/// holds only the declaration still defines it.
pub(crate) fn hook_decl(generator: &mut SchemaGenerator) -> Schema {
    let mut schema = HookDeclFields::json_schema(generator);
    let formats = generator.subschema_for::<Batch<BinaryFormat>>();
    // A claim list of section 4.3: at least one value, each once. A reply may leave it out; the
    // manifest must list it, which the manifest schema adds.
    let claims = |item: Value| {
        Value::from(
            json_schema!({"type": "array", "items": item, "minItems": 1, "uniqueItems": true}),
        )
    };
    let slug =
        Value::from(json_schema!({"type": "string", "pattern": "^[a-z][a-z0-9-]*(?![\\s\\S])"}));
    let suffix = Value::from(json_schema!({
        "type": "string",
        "maxLength": 32,
        "pattern": "^\\.[a-z0-9]+(\\.[a-z0-9]+)*(?![\\s\\S])"
    }));
    let when = |kind: &str, key: &str, list: Value| {
        Value::from(json_schema!({
            "if": {"properties": {"kind": {"const": kind}}, "required": ["kind"]},
            "then": {"properties": {key: list}}
        }))
    };
    schema.insert(
        "allOf".into(),
        Value::from([
            Value::from(json_schema!({
                "if": {"properties": {"kind": {"const": "binary-extractor"}}, "required": ["kind"]},
                "then": {"properties": {"formats": formats}, "required": ["formats"]}
            })),
            when("tagger", "tags", claims(slug.clone())),
            when("extractor", "suffixes", claims(suffix)),
            when("recipe", "harnesses", claims(slug)),
        ]),
    );
    schema
}

/// A request or notification, dispatched on its method.
struct Call;

impl JsonSchema for Call {
    fn schema_name() -> Cow<'static, str> {
        "Call".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let cases: Vec<Value> = METHODS
            .iter()
            .map(|method| method.case(generator))
            .collect();
        json_schema!({
            "description": text::CALL,
            "type": "object",
            "properties": {"method": {"type": "string", "minLength": 1}},
            "required": ["method"],
            "allOf": cases
        })
    }
}

/// One message of plugin protocol v1: the root of the published schema.
///
/// The root checks the `jsonrpc` member, then dispatches a message with a `method` to its rule
/// and checks any other message as a response.
#[non_exhaustive]
pub struct ProtocolMessage;

impl JsonSchema for ProtocolMessage {
    fn schema_name() -> Cow<'static, str> {
        "ProtocolMessage".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let call = generator.subschema_for::<Call>();
        let response = generator.subschema_for::<Response>();
        let version = generator.subschema_for::<JsonRpc>();
        for result in METHODS.iter().filter_map(|method| method.result) {
            (result.define)(generator);
        }
        generator.subschema_for::<PluginDeclaration>();
        json_schema!({
            "type": "object",
            "properties": {"jsonrpc": version},
            "required": ["jsonrpc"],
            "allOf": [{"if": {"required": ["method"]}, "then": call, "else": response}]
        })
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use rstest::rstest;
    use schemars::generate::SchemaSettings;

    use super::*;
    use crate::error_codes::doc_blocks::{self, Section};
    use crate::protocol::HookDecl;

    const DOC: &str = include_str!("../../../../docs/contract/plugin-protocol.md");

    /// The schema of `T` on its own, as the protocol generator builds it.
    fn alone<T: JsonSchema>() -> (String, Value) {
        let schema = SchemaSettings::draft2020_12()
            .into_generator()
            .into_root_schema_for::<T>()
            .to_value();
        (T::schema_id().into_owned(), schema)
    }

    /// The core restates the common definitions its wire types name, since it depends on no
    /// other slopvac crate. A stand-in must carry the common type's schema id and schema, or a
    /// generator that meets both would keep one of them silently.
    #[test]
    fn the_core_stand_ins_equal_the_common_definitions() {
        use slopvac_plugin::schema as core;
        assert_eq!(alone::<core::RuleId>(), alone::<slopvac_model::RuleId>());
        assert_eq!(
            alone::<core::Severity>(),
            alone::<slopvac_model::Severity>()
        );
        assert_eq!(
            alone::<core::ContextTag>(),
            alone::<slopvac_model::ContextTag>()
        );
    }

    /// Section 5.1 of plugin-protocol.md, whose method table the drift test checks. Its prefix
    /// differs from the `generated` blocks of section 10, whose reader refuses a block with its
    /// own prefix anywhere else in the document.
    const SECTION_5_1: Section = Section {
        level: 3,
        title: "5.1 Methods",
        prefix: "method-table",
        label: "section 5.1",
        indents: &[""],
    };

    /// Where the table links each definition.
    const DEFS: &str = "../../schemas/v3/plugin-protocol.schema.json#/$defs/";

    /// The `$defs` name that `ty` defines.
    fn def_name(ty: TypeRef, generator: &mut SchemaGenerator) -> String {
        let reference = (ty.define)(generator).to_value();
        reference["$ref"]
            .as_str()
            .and_then(|target| target.strip_prefix("#/$defs/"))
            .unwrap_or_else(|| panic!("not a reference to a definition: {reference}"))
            .to_owned()
    }

    /// The method table of section 5.1: one row per hook method of [`METHODS`], in its order.
    fn hook_method_table() -> String {
        let mut generator = SchemaSettings::draft2020_12().into_generator();
        let mut table =
            String::from("| Kind | Method | Params | Result | Purpose |\n|---|---|---|---|---|\n");
        for method in METHODS {
            let Some(purpose) = method.purpose else {
                continue;
            };
            let kind = method
                .name
                .split_once('/')
                .map_or(method.name, |(kind, _)| kind);
            let params = def_name(method.params.unwrap(), &mut generator);
            let result = def_name(method.result.unwrap(), &mut generator);
            writeln!(
                table,
                "| {kind} | `{}` | [`{params}`]({DEFS}{params}) | [`{result}`]({DEFS}{result}) | {purpose} |",
                method.name
            )
            .unwrap();
        }
        table
    }

    /// Check section 5.1 of `doc`: it must hold the generated method table in its `hooks` block,
    /// and no other table.
    fn method_table_drift(doc: &str) -> Result<(), String> {
        let expected = hook_method_table();
        let found = doc_blocks::block_in(doc, &SECTION_5_1, "hooks")?;
        if found != expected {
            return Err(format!(
                "plugin-protocol.md section 5.1 is out of date; replace the `hooks` block with:\n{expected}"
            ));
        }
        let scan = doc_blocks::scan(doc, &SECTION_5_1)?;
        let names: Vec<&str> = scan.blocks.iter().map(|b| b.name.as_str()).collect();
        if names != ["hooks"] {
            return Err(format!(
                "section 5.1 needs exactly one `method-table:` block, `hooks`; found {names:?}"
            ));
        }
        // A table is what a Markdown renderer draws, outer pipes or not, inside a block or out.
        let text = doc_blocks::section_text(doc, &SECTION_5_1)
            .ok_or_else(|| "the `### 5.1 Methods` heading is missing".to_owned())?;
        let tables = pulldown_cmark::Parser::new_ext(&text, pulldown_cmark::Options::ENABLE_TABLES)
            .filter(|event| {
                matches!(
                    event,
                    pulldown_cmark::Event::Start(pulldown_cmark::Tag::Table(_))
                )
            })
            .count();
        if tables != 1 {
            return Err(format!(
                "section 5.1 needs exactly one table, the generated one; found {tables}"
            ));
        }
        Ok(())
    }

    #[test]
    fn the_committed_method_table_matches_the_generated_one() {
        assert_eq!(method_table_drift(DOC), Ok(()));
    }

    /// The committed document with `extra` added after the `hooks` block of section 5.1.
    fn with_after_the_table(extra: &str) -> String {
        let end = "<!-- method-table:hooks end -->\n";
        assert_eq!(DOC.matches(end).count(), 1);
        DOC.replacen(end, &format!("{end}\n{extra}\n"), 1)
    }

    #[rstest]
    #[case::without_outer_pipes("Kind | Method\n--- | ---\nx | `x/y`\n")]
    #[case::in_another_block(
        "<!-- method-table:other begin -->\n| Kind | Method |\n|---|---|\n| x | `x/y` |\n<!-- method-table:other end -->\n"
    )]
    #[case::after_a_quoted_heading("> ### Note\n\nKind | Method\n--- | ---\nx | `x/y`\n")]
    #[case::after_a_heading_in_a_list_item("- ### Note\n\nKind | Method\n--- | ---\nx | `x/y`\n")]
    fn a_second_table_in_section_5_1_fails_the_drift_check(#[case] extra: &str) {
        let doc = with_after_the_table(extra);
        assert!(method_table_drift(&doc).is_err(), "passed with:\n{extra}");
    }

    #[test]
    fn every_hook_kind_has_one_row() {
        let table = hook_method_table();
        for kind in crate::HookKind::ALL {
            let row = format!("| {} | `{}` |", kind.as_str(), kind.method());
            assert_eq!(table.matches(&row).count(), 1, "{row} in\n{table}");
        }
        assert_eq!(table.lines().count(), 2 + crate::HookKind::ALL.len());
    }

    /// The schema of `T` from a fresh generator, as the document that generator writes.
    fn standalone<T: JsonSchema>() -> Value {
        SchemaSettings::draft2020_12()
            .into_generator()
            .into_root_schema_for::<T>()
            .to_value()
    }

    /// Every `$ref` under `value`.
    fn references(value: &Value, found: &mut Vec<String>) {
        match value {
            Value::Object(map) => {
                for (key, member) in map {
                    match (key.as_str(), member) {
                        ("$ref", Value::String(target)) => found.push(target.clone()),
                        _ => references(member, found),
                    }
                }
            }
            Value::Array(items) => items.iter().for_each(|item| references(item, found)),
            _ => {}
        }
    }

    #[rstest]
    #[case::hook_declaration(standalone::<HookDecl>)]
    #[case::plugin_declaration(standalone::<PluginDeclaration>)]
    #[case::initialize_result(standalone::<InitializeResult>)]
    fn a_standalone_schema_defines_every_definition_it_refers_to(#[case] build: fn() -> Value) {
        let document = build();
        let mut found = Vec::new();
        references(&document, &mut found);
        assert!(!found.is_empty(), "the document refers to nothing");
        for target in found {
            let name = target
                .strip_prefix("#/$defs/")
                .unwrap_or_else(|| panic!("{target} points outside the document"));
            assert!(
                document["$defs"].get(name).is_some(),
                "{target} is not defined in {document}"
            );
        }
    }
}
