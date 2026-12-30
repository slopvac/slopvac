//! Schema helpers for what `#[derive(JsonSchema)]` attributes cannot say on their own.
//!
//! `slopvac-schemas` writes `schemas/v3` from the Rust types with the generator that
//! [`settings`] configures; the crates that check a document against a generated schema use
//! the same settings. Apply a
//! helper with `#[schemars(transform = ...)]` or `#[schemars(extend("key" = ...))]`.

use schemars::Schema;
use schemars::generate::{Contract, SchemaSettings};
use schemars::json_schema;
use schemars::transform::RecursiveTransform;
use serde_json::{Map, Value};

/// Where the v3 schemas are published; each file's `$id` is this base plus its file name.
/// It is `schema_base` of `docs/site.toml`, which the build script reads.
pub(crate) const BASE: &str = match option_env!("SLOPVAC_SCHEMA_BASE") {
    Some(base) => base,
    None => SHIPPED_BASE,
};

/// The base for a build without `docs/site.toml`, such as one from a source distribution.
/// A test keeps it equal to `schema_base`.
pub(crate) const SHIPPED_BASE: &str = "https://slopvac.dev/schemas/v3/";

/// A lower-case letter, then lower-case letters, digits and hyphens: plugin, category, genre
/// and context ids.
pub const SLUG: &str = r"^[a-z][a-z0-9-]*(?![\s\S])";

/// A category as a report names it: `<category>` for the built-in plugin `core`, and
/// `<plugin>:<category>` for another plugin. A `core:` prefix is not allowed.
pub(crate) const CATEGORY_NAME: &str = r"^(?!core:)([a-z][a-z0-9-]*:)?[a-z][a-z0-9-]*(?![\s\S])";

/// A genre as a report names it: `<genre>` for a core genre and `<plugin>:<genre>` for a
/// plugin's. It is the `Ref` form of `config.schema.json`.
pub(crate) const GENRE_REF: &str = r"^([a-z][a-z0-9-]*:)?[a-z][a-z0-9-]*(?![\s\S])";

/// Stable kebab-case: lower-case words of letters and digits joined by single hyphens.
pub const KEBAB: &str = r"^[a-z][a-z0-9]*(-[a-z0-9]+)*(?![\s\S])";

/// A qualified rule id `<plugin>:<id>`.
pub(crate) const RULE_ID: &str = r"^[a-z][a-z0-9-]*:[A-Za-z0-9][A-Za-z0-9._-]*(?![\s\S])";

/// The `$id` of the published schema file `file`, such as `common.schema.json`.
#[must_use]
pub fn id(file: &str) -> String {
    format!("{BASE}{file}")
}

/// The settings every v3 schema uses: draft 2020-12, stated explicitly so a change of the
/// schemars default cannot move the dialect. On every subschema they drop the `format` that
/// schemars adds to Rust number types, write a closed set of strings as a plain `enum`, and
/// join each description onto one line per paragraph.
#[must_use]
pub fn settings(contract: Contract) -> SchemaSettings {
    let mut settings = SchemaSettings::draft2020_12();
    settings.contract = contract;
    settings
        .with_transform(RecursiveTransform(plain_numbers))
        .with_transform(RecursiveTransform(plain_enums))
        .with_transform(RecursiveTransform(one_line_descriptions))
}

/// Join the lines of a doc comment into one line per paragraph, so a description reads the
/// same however the source wraps it.
pub(crate) fn one_line_descriptions(schema: &mut Schema) {
    if let Some(Value::String(text)) = schema.get_mut("description") {
        let joined = text
            .split("\n\n")
            .map(|paragraph| paragraph.split_whitespace().collect::<Vec<_>>().join(" "))
            .collect::<Vec<_>>()
            .join("\n\n");
        *text = joined;
    }
}

/// Closed object with `x-` extension keys: unknown keys are errors, keys that start with
/// `x-` are allowed and ignored.
pub fn x_extensions(schema: &mut Schema) {
    schema.insert("additionalProperties".into(), Value::Bool(false));
    schema.insert(
        "patternProperties".into(),
        Value::from(json_schema!({"^x-": true})),
    );
}

/// A regular-expression alternation, with no anchors and no group around it, that matches the
/// decimal numbers from 0 to `max` and nothing else: no sign, no leading zero, no number above
/// `max`. A schema pattern uses it to bound a number inside a string, as the reader does, and it
/// stays within the syntax that ECMAScript and the `regex` crate share.
#[must_use]
pub fn number_at_most(max: u64) -> String {
    let digits = max.to_string();
    if max == 0 {
        return digits;
    }
    let len = digits.len();
    let free = |n: usize| match n {
        0 => String::new(),
        1 => "[0-9]".to_owned(),
        n => format!("[0-9]{{{n}}}"),
    };
    let mut alternatives = vec!["0".to_owned()];
    if len > 1 {
        // Shorter than `max`: any number from 1 digit up to `len - 1` digits.
        alternatives.push(format!("[1-9][0-9]{{0,{}}}", len - 2));
    }
    // As long as `max`: it shares a prefix with `max` and then has a smaller digit.
    for (i, digit) in digits.char_indices() {
        let low = if i == 0 { '1' } else { '0' };
        if digit > low {
            let top = char::from(digit as u8 - 1);
            let class = if top == low {
                low.to_string()
            } else {
                format!("{low}-{top}")
            };
            alternatives.push(format!("{}[{class}]{}", &digits[..i], free(len - i - 1)));
        }
    }
    alternatives.push(digits);
    alternatives.join("|")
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

/// `{"if": .., "then": ..}`: a conditional for an `allOf` list.
#[must_use]
pub fn if_then(condition: &Value, then: &Value) -> Value {
    Value::from(json_schema!({"if": condition, "then": then}))
}

/// `dependentRequired`: each key names the members that must come with it.
#[must_use]
pub(crate) fn dependent_required(pairs: &[(&str, &[&str])]) -> Value {
    Value::Object(
        pairs
            .iter()
            .map(|(key, with)| ((*key).to_owned(), Value::from(*with)))
            .collect::<Map<_, _>>(),
    )
}

/// Drop the `format` schemars adds to Rust number types (`uint`, `double` and the like).
/// They are not JSON Schema formats, and validators only ignore them.
pub(crate) fn plain_numbers(schema: &mut Schema) {
    let numeric = match schema.get("type") {
        Some(Value::String(t)) => t == "integer" || t == "number",
        Some(Value::Array(ts)) => ts.iter().any(|t| t == "integer" || t == "number"),
        _ => false,
    };
    if numeric
        && schema
            .get("format")
            .and_then(Value::as_str)
            .is_some_and(is_rust_number_format)
    {
        schema.remove("format");
    }
}

fn is_rust_number_format(format: &str) -> bool {
    matches!(
        format,
        "int" | "uint" | "float" | "double" | "int8" | "uint8" | "int16" | "uint16"
    ) || matches!(
        format,
        "int32" | "uint32" | "int64" | "uint64" | "int128" | "uint128"
    )
}

/// Write a closed set of strings as `{"enum": [...]}`, and a string `const` without `type`.
/// schemars writes a unit enum as a `oneOf` of `const` schemas when its variants carry doc
/// comments, and adds `"type": "string"`; both say the same as the plain form.
pub(crate) fn plain_enums(schema: &mut Schema) {
    let consts = schema
        .get("oneOf")
        .and_then(Value::as_array)
        .and_then(|alts| {
            alts.iter()
                .map(|alt| {
                    let obj = alt.as_object()?;
                    let only_const = obj
                        .keys()
                        .all(|k| matches!(k.as_str(), "const" | "type" | "description"));
                    let value = obj.get("const")?;
                    (only_const && value.is_string()).then(|| value.clone())
                })
                .collect::<Option<Vec<_>>>()
        });
    if let Some(values) = consts {
        schema.remove("oneOf");
        schema.insert("enum".into(), Value::Array(values));
    }
    strip_string_type(schema);
}

/// Drop `"type": "string"` beside an `enum` of strings or a string `const`: the values say it.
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// `schema_base` of `docs/site.toml`, read with a TOML parser.
    fn configured_schema_base() -> String {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/site.toml");
        let site: toml::Table = std::fs::read_to_string(path).unwrap().parse().unwrap();
        site["schema_base"].as_str().unwrap().to_owned()
    }

    #[test]
    fn the_schema_base_comes_from_docs_site_toml() {
        assert_eq!(BASE, configured_schema_base());
        assert_eq!(
            id("common.schema.json"),
            format!("{BASE}common.schema.json")
        );
    }

    /// The parser that `build.rs` runs, included here so it can see other configurations.
    mod build_script {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/build/schema_base.rs"));

        use std::io::{Error, ErrorKind};

        #[test]
        fn the_build_script_takes_whatever_base_the_file_configures() {
            let text = concat!(
                "site_url = \"https://docs.test/\"\n",
                "# schema_base = \"https://commented.test/schemas/v3/\"\n",
                "schema_base = 'https://docs.test/x/schemas/v3/' # the $id prefix\n",
            );
            assert_eq!(
                schema_base(Ok(text.to_owned())),
                Ok(Some("https://docs.test/x/schemas/v3/".to_owned()))
            );
        }

        #[test]
        fn the_build_script_falls_back_only_when_the_file_or_key_is_missing() {
            let missing = Err(Error::from(ErrorKind::NotFound));
            assert_eq!(schema_base(missing), Ok(None));
            assert_eq!(
                schema_base(Ok("site_url = \"https://docs.test/\"\n".to_owned())),
                Ok(None)
            );
            let denied = Err(Error::from(ErrorKind::PermissionDenied));
            assert!(schema_base(denied).is_err());
        }

        #[test]
        fn the_build_script_rejects_a_malformed_file_or_base() {
            for text in [
                "schema_base = \"https://docs.test/schemas/v3/\"\nschema_base = \"x\"\n",
                "schema_base = \"https://docs.test/schemas/v3/\n",
                "schema_base = \"http://docs.test/schemas/v3/\"\n",
                "schema_base = \"https://docs.test/schemas/v2/\"\n",
                "schema_base = 3\n",
            ] {
                assert!(schema_base(Ok(text.to_owned())).is_err(), "{text}");
            }
        }
    }

    #[test]
    fn the_shipped_base_equals_the_configured_one() {
        assert_eq!(SHIPPED_BASE, configured_schema_base());
    }

    #[test]
    fn number_at_most_matches_exactly_the_numbers_up_to_the_bound() {
        let max = u64::MAX;
        let pattern = regex::Regex::new(&format!("^(?:{})$", number_at_most(max))).unwrap();
        for ok in [
            "0",
            "7",
            "10",
            "99999",
            "18446744073709551615",
            "18446744073709551609",
        ] {
            assert!(pattern.is_match(ok), "{ok}");
        }
        for bad in [
            "18446744073709551616",
            "18446744073709551620",
            "99999999999999999999",
            "184467440737095516150",
            "01",
            "",
            "-1",
        ] {
            assert!(!pattern.is_match(bad), "{bad}");
        }
    }

    #[test]
    fn number_at_most_agrees_with_a_comparison_on_small_bounds() {
        for max in [0_u64, 1, 9, 10, 19, 20, 99, 100, 101, 250, 999, 1000] {
            let pattern = regex::Regex::new(&format!("^(?:{})$", number_at_most(max))).unwrap();
            for n in 0..=1200_u64 {
                assert_eq!(pattern.is_match(&n.to_string()), n <= max, "{n} <= {max}");
            }
        }
    }

    /// Run every transform that [`settings`] installs over `value`, as the generator does on
    /// each schema it writes.
    fn through_settings(value: Value) -> Value {
        let mut schema = Schema::try_from(value).unwrap();
        for transform in &mut settings(Contract::Deserialize).transforms {
            transform.transform(&mut schema);
        }
        schema.to_value()
    }

    fn apply(f: fn(&mut Schema), value: Value) -> Value {
        let mut schema = Schema::try_from(value).unwrap();
        f(&mut schema);
        schema.to_value()
    }

    #[test]
    fn documented_unit_variants_become_a_plain_enum() {
        let got = through_settings(json!({"oneOf": [
            {"type": "string", "const": "a", "description": "A."},
            {"type": "string", "const": "b"}
        ]}));
        assert_eq!(got, json!({"enum": ["a", "b"]}));
    }

    #[test]
    fn a_one_of_with_a_real_subschema_is_kept() {
        let input = json!({"oneOf": [{"const": "a"}, {"type": "integer"}]});
        assert_eq!(through_settings(input.clone()), input);
    }

    #[test]
    fn rust_number_formats_are_dropped_and_real_formats_kept() {
        assert_eq!(
            through_settings(json!({"type": "integer", "format": "uint", "minimum": 0})),
            json!({"type": "integer", "minimum": 0})
        );
        let date = json!({"type": "string", "format": "date-time"});
        assert_eq!(through_settings(date.clone()), date);
    }

    #[test]
    fn a_wrapped_doc_comment_becomes_one_line_per_paragraph() {
        assert_eq!(
            through_settings(json!({"description": "One\nline.\n\nTwo\n  more."})),
            json!({"description": "One line.\n\nTwo more."})
        );
    }

    #[test]
    fn the_settings_reach_nested_subschemas() {
        assert_eq!(
            through_settings(json!({"properties": {"n": {"type": "integer", "format": "uint8"}}})),
            json!({"properties": {"n": {"type": "integer"}}})
        );
    }

    #[test]
    fn an_optional_member_loses_only_its_null_alternative() {
        assert_eq!(
            apply(absent_not_null, json!({"type": ["string", "null"]})),
            json!({"type": "string"})
        );
        assert_eq!(
            apply(
                absent_not_null,
                json!({"anyOf": [{"$ref": "#/$defs/Span"}, {"type": "null"}]})
            ),
            json!({"$ref": "#/$defs/Span"})
        );
    }
}
