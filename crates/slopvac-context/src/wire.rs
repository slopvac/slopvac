//! Schema-only types for a genre file.
//!
//! The reader (`GenreSpec`) checks a file by hand and keeps its own messages. These types
//! describe the same file so the generator can write `schemas/v3/genre.schema.json`. No code
//! reads a value of them. Each enum list, bound and default comes from the constant or the enum
//! the reader uses, and `slopvac-schemas/tests/genre_agreement.rs` runs the conformance corpus
//! through the reader and through the schema generated here.
//!
//! The name and level definitions and the category dials are the ones in
//! `config.schema.json`. They are taken from `slopvac_config::config_schema` instead of being
//! written again, so the pattern, the level list and the dials have one source. The generator
//! then links each to the config file.

use std::borrow::Cow;
use std::marker::PhantomData;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use slopvac_config::MinString;
use slopvac_model::{ContextTag, GenreId, SchemaVersion, x_extensions};
use slopvac_rules::schema_generator;

use crate::genre::{Profile, SIGNAL_FIELDS, SIGNAL_RULES, SignalKind};
use crate::schema::{DEFAULT_MIN_SCORE, DEFAULT_WEIGHT, EXCLUSIVE_MINIMUM, MIN_SIGNALS};

/// A definition of `config.schema.json`, as that file's generator wrote it. `genre_schema`
/// checks that every definition it takes exists and converts to a schema before it generates
/// anything, and reports a failure with its cause. The empty schema here is therefore never
/// taken in a run that succeeds, and the generator refuses it if it ever is, because the
/// definition would no longer match the config file's.
fn config_definition(name: &str) -> Schema {
    let definition = slopvac_config::config_schema()
        .get("$defs")
        .and_then(|defs| defs.get(name))
        .cloned();
    match definition.map(Schema::try_from) {
        Some(Ok(schema)) => schema,
        Some(Err(_)) | None => json_schema!({}),
    }
}

/// Declare a unit type whose schema is a definition of `config.schema.json`.
macro_rules! config_definitions {
    ($($(#[$meta:meta])* $name:ident),+ $(,)?) => {$(
        $(#[$meta])*
        struct $name;

        impl JsonSchema for $name {
            fn schema_name() -> Cow<'static, str> {
                stringify!($name).into()
            }

            fn json_schema(_: &mut SchemaGenerator) -> Schema {
                config_definition(stringify!($name))
            }
        }
    )+};
}

config_definitions! {
    /// A style or genre name, as a bare name or `<plugin>:<name>`.
    Ref,
    /// A rule or category name, as a bare name or `<plugin>:<id>`.
    RuleKey,
    /// The level a rule or category reports at.
    RuleLevel,
}

/// Per-category dials. The definition refers to `RuleLevel`, which a reference to this type
/// cannot register, so register it here.
struct CategorySettings;

impl JsonSchema for CategorySettings {
    fn schema_name() -> Cow<'static, str> {
        "CategorySettings".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        generator.subschema_for::<RuleLevel>();
        config_definition("CategorySettings")
    }
}

/// An object whose keys are rule or category names and whose values are `V`: `propertyNames`
/// takes the `RuleKey` definition and `additionalProperties` takes `V`.
struct Keyed<V>(PhantomData<V>);

impl<V: JsonSchema> JsonSchema for Keyed<V> {
    fn schema_name() -> Cow<'static, str> {
        format!("Keyed{}", V::schema_name()).into()
    }

    fn inline_schema() -> bool {
        true
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "object",
            "propertyNames": generator.subschema_for::<RuleKey>(),
            "additionalProperties": generator.subschema_for::<V>(),
        })
    }
}

/// A front matter value that a signal compares with: a string, a number or a boolean.
struct ScalarValue;

impl JsonSchema for ScalarValue {
    fn schema_name() -> Cow<'static, str> {
        "ScalarValue".into()
    }

    fn inline_schema() -> bool {
        true
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({"type": ["string", "number", "boolean"]})
    }
}

/// The closed object of a signal, and the fields that each kind needs and refuses. Each row
/// of [`SIGNAL_RULES`] becomes one `if` on the kinds and a `then` that requires the field the
/// kind needs and refuses the others.
fn signal_object(schema: &mut Schema) {
    x_extensions(schema);
    let conditions: Vec<Schema> = SIGNAL_RULES
        .iter()
        .map(|rule| {
            let kinds: Vec<&str> = rule.kinds.iter().map(|kind| kind.as_str()).collect();
            let kind = match kinds.as_slice() {
                [only] => json_schema!({"const": only}),
                _ => json_schema!({"enum": kinds}),
            };
            let refused: Vec<Schema> = SIGNAL_FIELDS
                .iter()
                .filter(|field| !rule.takes.contains(field))
                .map(|field| json_schema!({"required": [field]}))
                .collect();
            json_schema!({
                "if": {"properties": {"kind": kind}},
                "then": {"required": [rule.needs], "not": {"anyOf": refused}},
            })
        })
        .collect();
    if let Some(all_of) = json_schema!({"allOf": conditions}).get("allOf") {
        schema.insert("allOf".into(), all_of.clone());
    }
}

/// One detection signal. kind selects which other field applies: path takes a glob over the
/// file path, front-matter takes a key and an optional value, heading takes a PCRE2 pattern
/// over heading text, and text takes a PCRE2 pattern over the body.
#[derive(JsonSchema)]
#[schemars(transform = signal_object)]
#[expect(
    dead_code,
    reason = "schema only: the derive reads the fields and no code reads a value"
)]
struct Signal {
    kind: SignalKind,
    #[schemars(extend("exclusiveMinimum" = EXCLUSIVE_MINIMUM, "default" = DEFAULT_WEIGHT))]
    weight: Option<f64>,
    glob: Option<MinString>,
    key: Option<MinString>,
    equals: Option<ScalarValue>,
    pattern: Option<MinString>,
}

/// Signals that suggest the genre. A document scores the sum of the weights of the signals
/// that match. The genre is a candidate when the score reaches min_score.
#[derive(JsonSchema)]
#[schemars(transform = x_extensions)]
#[expect(
    dead_code,
    reason = "schema only: the derive reads the fields and no code reads a value"
)]
#[expect(
    clippy::doc_markdown,
    reason = "the text is the published description, which names the member without backticks"
)]
struct Detect {
    #[schemars(extend("exclusiveMinimum" = EXCLUSIVE_MINIMUM, "default" = DEFAULT_MIN_SCORE))]
    min_score: Option<f64>,
    #[schemars(extend("minItems" = MIN_SIGNALS))]
    signals: Vec<Signal>,
}

/// A genre file. Unknown keys are errors; keys that start with `x-` are ignored. Semantics are
/// specified in docs/contract/plugins.md.
#[derive(JsonSchema)]
#[schemars(transform = x_extensions)]
#[expect(
    dead_code,
    reason = "schema only: the derive reads the fields and no code reads a value"
)]
struct GenreDocument {
    schema_version: SchemaVersion,
    id: GenreId,
    title: Option<MinString>,
    description: Option<MinString>,
    /// Typical documents, for people.
    surfaces: Option<MinString>,
    /// Genres this one builds on, lowest first. Their settings apply below this genre's.
    #[schemars(extend("uniqueItems" = true))]
    extends: Option<Vec<Ref>>,
    profile: Option<Profile>,
    detect: Option<Detect>,
    /// Styles the genre activates, in order.
    styles: Option<Vec<Ref>>,
    /// Context tags that every document of this genre carries, whole document, at confidence 1.
    /// A genre that extends this one inherits them. Use it for a context that only a declaration
    /// should set, such as security, which no vocabulary signal may infer.
    #[schemars(extend("uniqueItems" = true))]
    contexts: Option<Vec<ContextTag>>,
    /// Levels keyed by category name. Keys are data, so the x- convention does not apply.
    categories: Option<Keyed<CategorySettings>>,
    /// Levels keyed by rule name. Keys are data, so the x- convention does not apply.
    rules: Option<Keyed<RuleLevel>>,
}

/// Why the genre schema could not be generated.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum GenreSchemaError {
    /// The config schema is not a valid schema.
    #[error("config.schema.json is not a valid schema")]
    InvalidConfigSchema {
        /// Why the conversion failed.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    /// A definition that the genre schema takes from the config schema is not a valid schema.
    #[error("the `{name}` definition of config.schema.json is not a valid schema")]
    InvalidConfigDefinition {
        /// The definition name.
        name: String,
        /// Why the conversion failed.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    /// The config schema has no definition of this name, so the genre schema cannot take it.
    #[error("config.schema.json defines no `{name}`, which the genre schema takes from it")]
    MissingConfigDefinition {
        /// The definition name.
        name: String,
    },
}

/// The definitions of `config.schema.json` that the genre schema takes.
const CONFIG_DEFINITIONS: [&str; 4] = ["Ref", "RuleKey", "RuleLevel", "CategorySettings"];

/// Refuse a config schema that lacks a definition the genre schema takes, or whose definition
/// is no schema. Without this check a missing definition would become an unrestricted local
/// one, and the generator links only the definitions that another file owns.
fn check_config_definitions(config: &Schema) -> Result<(), GenreSchemaError> {
    for name in CONFIG_DEFINITIONS {
        let Some(definition) = config.get("$defs").and_then(|defs| defs.get(name)) else {
            return Err(GenreSchemaError::MissingConfigDefinition {
                name: name.to_owned(),
            });
        };
        Schema::try_from(definition.clone()).map_err(|source| {
            GenreSchemaError::InvalidConfigDefinition {
                name: name.to_owned(),
                source: Box::new(source),
            }
        })?;
    }
    Ok(())
}

/// The schema of a genre file, with its `$defs`. The references to config definitions stay
/// local here, and `slopvac-schemas` points them at the config schema. `slopvac-schemas`
/// writes it to `schemas/v3/genre.schema.json`.
///
/// # Errors
///
/// [`GenreSchemaError::MissingConfigDefinition`] when the config schema lacks a definition
/// that the genre schema takes from it, [`GenreSchemaError::InvalidConfigSchema`] when the
/// config schema is no schema, and [`GenreSchemaError::InvalidConfigDefinition`] when one of
/// those definitions is no schema. The last two keep the conversion error as their source.
pub fn genre_schema() -> Result<Schema, GenreSchemaError> {
    genre_schema_from(slopvac_config::config_schema())
}

/// [`genre_schema`] for the given config schema, so a test can hand it one that fails.
fn genre_schema_from<C>(config: C) -> Result<Schema, GenreSchemaError>
where
    Schema: TryFrom<C>,
    <Schema as TryFrom<C>>::Error: std::error::Error + Send + Sync + 'static,
{
    let config = Schema::try_from(config).map_err(|source| {
        GenreSchemaError::InvalidConfigSchema {
            source: Box::new(source),
        }
    })?;
    check_config_definitions(&config)?;
    Ok(schema_generator().into_root_schema_for::<GenreDocument>())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
mod tests {
    use std::collections::BTreeSet;

    use serde_json::{Value, json};

    use super::*;

    /// The kind names that the `Signal` definition states: the `kind` enum, and the kinds
    /// that each per-kind condition (`allOf`) names.
    fn spelled(signal: &Value) -> (BTreeSet<String>, BTreeSet<String>) {
        let names = |v: &Value| -> Vec<String> {
            match v {
                Value::String(one) => vec![one.clone()],
                Value::Array(many) => many
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect(),
                _ => Vec::new(),
            }
        };
        let listed = names(&signal["properties"]["kind"]["enum"]);
        let conditions: Vec<String> = signal["allOf"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|c| {
                let kind = &c["if"]["properties"]["kind"];
                names(if kind.get("const").is_some() {
                    &kind["const"]
                } else {
                    &kind["enum"]
                })
            })
            .collect();
        (
            listed.into_iter().collect(),
            conditions.into_iter().collect(),
        )
    }

    #[test]
    fn the_enum_and_the_conditions_spell_each_kind_as_the_reader_reads_it() {
        let schema = genre_schema().unwrap().to_value();
        let (listed, conditioned) = spelled(&schema["$defs"]["Signal"]);
        assert_eq!(listed.len(), 4, "the schema lists every kind: {listed:?}");
        assert_eq!(
            listed, conditioned,
            "a condition names a kind the enum lacks, or the reverse"
        );
        for name in &listed {
            let read = serde_json::from_value::<SignalKind>(json!(name));
            assert!(
                read.is_ok(),
                "the reader refuses `{name}`, which the schema accepts"
            );
        }
    }

    #[test]
    fn a_config_schema_that_is_not_a_schema_is_refused_with_its_cause() {
        let err = genre_schema_from(json!(42)).unwrap_err();
        assert!(
            std::error::Error::source(&err).is_some(),
            "the cause is lost: {err}"
        );
    }

    #[test]
    fn a_config_definition_that_is_not_a_schema_is_refused_with_its_cause() {
        let config = json!({"$defs": {
            "Ref": 42, "RuleKey": {}, "RuleLevel": {}, "CategorySettings": {}
        }});
        let refused = genre_schema_from(config);
        assert!(refused.is_err(), "a definition that is no schema was taken");
        assert!(std::error::Error::source(&refused.unwrap_err()).is_some());
    }

    #[test]
    fn a_config_schema_without_ref_is_refused_by_name() {
        let config =
            json_schema!({"$defs": {"RuleKey": {}, "RuleLevel": {}, "CategorySettings": {}}});
        assert!(matches!(
            check_config_definitions(&config),
            Err(GenreSchemaError::MissingConfigDefinition { name }) if name == "Ref"
        ));
    }

    #[test]
    fn a_config_schema_without_any_definitions_is_refused() {
        assert!(matches!(
            check_config_definitions(&json_schema!({})),
            Err(GenreSchemaError::MissingConfigDefinition { name }) if name == "Ref"
        ));
    }

    #[test]
    fn the_published_config_schema_has_every_definition_the_genre_schema_takes() {
        let config = Schema::try_from(slopvac_config::config_schema()).unwrap();
        assert!(check_config_definitions(&config).is_ok());
    }
}
