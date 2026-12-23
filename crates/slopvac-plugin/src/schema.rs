//! The JSON Schema of the hook wire types, behind the `schema` feature.
//!
//! The host's protocol schema, `schemas/v3/plugin-protocol.schema.json`, is generated from the
//! types of [`hooks`](crate::hooks) with this feature on. The core depends on no other slopvac
//! crate, so the few shared definitions that the wire types name, [`RuleId`], [`Severity`] and
//! [`ContextTag`], are restated here, as their derives produce them, with the schema id of the
//! common types they stand for: a generator that meets both keeps one definition. `slopvac-plugins` checks that each
//! stand-in's schema equals the common type's.

use std::borrow::Cow;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde_json::Value;

/// The descriptions of the hook definitions, one constant per definition. Each is the
/// `description` of the definition of the same name in the protocol schema.
pub mod text {
    /// Description of `PluginDocument`.
    pub const PLUGIN_DOCUMENT: &str = "One document in a batch. text is the full UTF-8 source. Every span in a result is a byte range into this text. path is present only when the plugin requested the document-path feature and the host granted it. It is relative to the project root, or <stdin>, or <external>/<file name>. It is never absolute.";

    /// Description of `PluginFinding`.
    pub const PLUGIN_FINDING: &str = "A finding as passed to fixers and scorers. Spans index the text of the document that carries the finding.";

    /// Description of `Tag`.
    pub const TAG: &str =
        "A context tag: kind, span, confidence and evidence, as the plan defines for taggers.";

    /// Description of `Segment`.
    pub const SEGMENT: &str = "A region of prose that the extractor hands to the rules. span is the source range it came from. text is the converted text when it differs from the source bytes in span; a finding in converted text maps to the whole span. context labels the region, for example prose or code.";

    /// Description of `WireSpan`: the description of common `Span`, and how it differs.
    pub const WIRE_SPAN: &str = "Half-open range [start, end) of byte offsets into the original file bytes, BOM included. The end is exclusive, start is at most end, and both offsets fall on code point boundaries and never between the CR and LF of one CRLF. See docs/contract/positions.md. Unlike common Span, this object is open (section 9).";

    /// Description of `RenderResult`.
    pub const RENDER_RESULT: &str = "Rendered text. The host writes it to stdout or to the file the user named. The host strips terminal control characters other than newline and tab before it writes to a terminal.";

    /// Description of `RecipeFile`.
    pub const RECIPE_FILE: &str = "One file operation in a recipe. path is relative to the project root, with no .. segment, no drive letter and no backslash. write creates or replaces the file. merge replaces a block that carries a slopvac marker, appends a managed block to an existing file that has none, and creates the file when it does not exist. remove deletes the file or the block. content is required for write and merge.";

    /// Description of `FixEdit`.
    pub const FIX_EDIT: &str = "An edit with the finding that authorizes it. finding is the zero-based index into the findings array of the same document in the request. The host accepts the edit only when span lies inside the span of that finding, endpoints included. A zero-width span is an insertion and follows the same rule.";
}

/// Drop the description of each member of an object schema. The doc comments of the fields are
/// for readers of the code. The published schema describes each definition and not its members.
pub fn bare_fields(schema: &mut Schema) {
    if let Some(Value::Object(properties)) = schema.get_mut("properties") {
        for member in properties.values_mut() {
            if let Value::Object(member) = member {
                member.remove("description");
            }
        }
    }
}

/// [`bare_fields`], and drop the description of the object itself, for an inline object that the
/// published schema does not describe.
pub fn bare_entry(schema: &mut Schema) {
    bare_fields(schema);
    schema.remove("description");
}

/// An optional member is absent or a real value, never `null`: drop the `null` alternative
/// schemars adds for an `Option`, the `null` it adds to the `enum` of an optional closed set
/// of strings, and the `null` default it adds for `#[serde(default)]`.
pub fn absent_not_null(schema: &mut Schema) {
    if schema.get("default") == Some(&Value::Null) {
        schema.remove("default");
    }
    if let Some(Value::Array(types)) = schema.get_mut("type") {
        types.retain(|t| t != "null");
        if types.len() == 1 {
            let only = types.remove(0);
            schema.insert("type".into(), only);
        }
    }
    if let Some(Value::Array(values)) = schema.get_mut("enum") {
        values.retain(|value| !value.is_null());
    }
    strip_string_type(schema);
    let null = Value::String("null".into());
    if let Some(Value::Array(any)) = schema.get_mut("anyOf")
        && any.iter().any(|alt| alt.get("type") == Some(&null))
    {
        any.retain(|alt| alt.get("type") != Some(&null));
        if any.len() == 1 {
            let only = any.remove(0);
            schema.remove("anyOf");
            if let Value::Object(map) = only {
                for (k, v) in map {
                    schema.insert(k, v);
                }
            }
        }
    }
}

/// Drop `"type": "string"` from a closed set of strings, whose `enum` or `const` says it.
fn strip_string_type(schema: &mut Schema) {
    let all_strings = schema
        .get("enum")
        .and_then(Value::as_array)
        .is_some_and(|values| values.iter().all(Value::is_string))
        || schema.get("const").is_some_and(Value::is_string);
    if all_strings && schema.get("type").and_then(Value::as_str) == Some("string") {
        schema.remove("type");
    }
}

/// A text span in a protocol message: the fields and bounds of common `Span`, but an open
/// object, as every protocol message is (plugin-protocol.md section 9).
#[derive(JsonSchema)]
#[schemars(rename = "WireSpan", description = text::WIRE_SPAN, transform = bare_fields)]
#[expect(
    dead_code,
    reason = "schema only: the derive reads the fields and no code reads a value"
)]
pub struct WireSpan {
    start: u64,
    end: u64,
}

/// The schema of common `RuleId`, a qualified rule id `<plugin>:<id>`.
pub struct RuleId;

impl JsonSchema for RuleId {
    fn schema_name() -> Cow<'static, str> {
        "RuleId".into()
    }

    fn schema_id() -> Cow<'static, str> {
        "slopvac_model::ids::RuleId".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "description": "Qualified rule identifier `<plugin>:<id>`. A rule from a category file has the id\n`<category>.<rule>`, for example `core:prose-craft.acronym-periods`; a rule a plugin reports\nmay use a bare id such as `core:passive-voice`. Short names resolve in configuration only\nwhere they are unambiguous; every output carries the qualified form.",
            "pattern": r"^[a-z][a-z0-9-]*:[A-Za-z0-9][A-Za-z0-9._-]*(?![\s\S])",
            "type": "string"
        })
    }
}

/// The schema of common `Severity`: `suggestion`, `warning` or `error`.
pub struct Severity;

impl JsonSchema for Severity {
    fn schema_name() -> Cow<'static, str> {
        "Severity".into()
    }

    fn schema_id() -> Cow<'static, str> {
        "slopvac_model::ids::Severity".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "description": "Finding severity. Excludes off: 2.x config accepts off to disable a rule, so off belongs\nto config, not to findings.",
            "oneOf": [
                {"const": "suggestion", "description": "Lowest severity.", "type": "string"},
                {"const": "warning", "description": "Gating warning.", "type": "string"},
                {"const": "error", "description": "Gating error.", "type": "string"}
            ]
        })
    }
}

/// The schema of common `ContextTag`, a kebab-case context label.
pub struct ContextTag;

impl JsonSchema for ContextTag {
    fn schema_name() -> Cow<'static, str> {
        "ContextTag".into()
    }

    fn schema_id() -> Cow<'static, str> {
        "slopvac_model::ids::ContextTag".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "description": "Text-context label such as prose or code.",
            "pattern": r"^[a-z][a-z0-9-]*(?![\s\S])",
            "type": "string"
        })
    }
}
