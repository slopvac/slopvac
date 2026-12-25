//! The reader and the JSON Schema give the same verdict on every case of the conformance
//! corpus. The reader (`Shape`) validates a document and keeps its spans; the schema, written
//! from the types in `wire.rs`, is what editors and other tools read. Both come from the same
//! constants, and this test is what proves it. A check that JSON Schema cannot state, such as a
//! name that must appear once, goes on `SHAPE_ONLY` with the reason.
#![allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use slopvac_config::tree::{parse_toml, parse_yaml};
use slopvac_config::{config_schema, validate_config, validate_frontmatter};

const BASE: &str = "https://slopvac.dev/schemas/v3/";

/// Corpus files that only the reader refuses, each with what JSON Schema cannot say.
const SHAPE_ONLY: &[(&str, &str)] = &[];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn published(file: &str) -> Value {
    let text = fs::read_to_string(root().join("schemas/v3").join(file)).unwrap();
    serde_json::from_str(&text).unwrap()
}

fn validator(schema: &Value) -> jsonschema::Validator {
    let mut refs = jsonschema::Registry::new();
    for file in ["common.schema.json", "config.schema.json"] {
        refs = refs.add(format!("{BASE}{file}"), published(file)).unwrap();
    }
    jsonschema::options()
        .with_registry(&refs.prepare().unwrap())
        .build(schema)
        .unwrap()
}

fn files(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            p.extension().is_some_and(|x| x == "toml" || x == "yaml") && !p.ends_with("cases.toml")
        })
        .collect();
    out.sort();
    out
}

/// What the reader says about a case, and what the schema says.
fn verdicts(kind: &str, path: &Path, schema: &jsonschema::Validator) -> (bool, bool) {
    let text = fs::read_to_string(path).unwrap();
    let (reader, instance) = if kind == "config" {
        let tree = parse_toml(&text).unwrap();
        (validate_config(&tree, &text).is_empty(), tree.to_json())
    } else {
        let tree = parse_yaml(&text).unwrap();
        (
            validate_frontmatter(&tree, &text).is_empty(),
            tree.to_json(),
        )
    };
    (reader, schema.is_valid(&instance))
}

fn disagreements(kind: &str, schema: &jsonschema::Validator) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = 0;
    for dir in ["valid", "invalid"] {
        let want = dir == "valid";
        let cases = root().join("schemas/v3/conformance").join(kind).join(dir);
        for path in files(&cases) {
            let name = path.file_name().unwrap().to_str().unwrap().to_owned();
            let (reader, by_schema) = verdicts(kind, &path, schema);
            seen += 1;
            assert_eq!(
                reader, want,
                "{kind}/{dir}/{name}: the reader disagrees with the corpus"
            );
            let id = format!("{kind}/{dir}/{name}");
            let shape_only = SHAPE_ONLY.iter().any(|(file, _)| *file == id);
            let expected = if shape_only { !want } else { want };
            if by_schema != expected {
                out.push(format!("{id}: reader {reader}, schema {by_schema}"));
            }
        }
    }
    assert!(seen > 0, "no {kind} corpus case ran");
    out
}

#[test]
fn the_published_config_schema_gives_the_readers_verdict_on_every_case() {
    let schema = validator(&published("config.schema.json"));
    assert_eq!(disagreements("config", &schema), Vec::<String>::new());
}

#[test]
fn the_generated_config_schema_gives_the_readers_verdict_on_every_case() {
    let schema = validator(&config_schema());
    assert_eq!(disagreements("config", &schema), Vec::<String>::new());
}

#[test]
fn the_published_front_matter_schema_gives_the_readers_verdict_on_every_case() {
    let schema = validator(&published("frontmatter.schema.json"));
    assert_eq!(disagreements("frontmatter", &schema), Vec::<String>::new());
}

#[test]
fn the_published_config_schema_states_the_built_in_exclude_list_as_the_default() {
    let schema = published("config.schema.json");
    let default = &schema["properties"]["exclude"]["default"];
    assert_eq!(
        default,
        &serde_json::json!([
            "**/node_modules/**",
            "**/apm_modules/**",
            "**/.venv/**",
            "**/venv/**",
            "**/dist/**",
            "**/build/**",
            "**/vendor/**",
            "**/target/**",
            "**/__pycache__/**",
            "**/CHANGELOG.md",
            "**/.git/**",
        ])
    );
}

/// `locale` is deprecated and has no effect (docs/contract/config.md, section 1.2): the schema
/// marks it so and keeps its values, so an existing config still validates. Front matter
/// refers to the same definition.
#[test]
fn the_config_schema_marks_locale_deprecated_and_keeps_its_values() {
    for schema in [published("config.schema.json"), config_schema()] {
        let locale = &schema["$defs"]["Locale"];
        assert_eq!(
            (&locale["deprecated"], &locale["enum"]),
            (
                &Value::Bool(true),
                &serde_json::json!(["en-US", "en-GB", "und"])
            ),
            "{locale}"
        );
        assert_eq!(
            schema["$defs"]["Settings"]["properties"]["locale"]["$ref"],
            "#/$defs/Locale"
        );
    }
    let front = published("frontmatter.schema.json");
    assert_eq!(
        front["$defs"]["Block"]["properties"]["locale"]["$ref"],
        "config.schema.json#/$defs/Settings/properties/locale"
    );
}

/// The schema states the reserved names in a pattern; the model owns the set. Every name in
/// the model's set is refused as an extra index name by the published schema, and an ordinary
/// name is not.
#[test]
fn the_published_config_schema_refuses_exactly_the_reserved_names_of_the_model() {
    let schema = validator(&published("config.schema.json"));
    let with_name = |name: &str| {
        serde_json::json!({
            "schema_version": 3,
            "index": { "extra": [{ "name": name, "source": "https://example.com/index" }] }
        })
    };
    for name in slopvac_model::RESERVED_NAMESPACES {
        assert!(!schema.is_valid(&with_name(name)), "`{name}` is accepted");
    }
    assert!(schema.is_valid(&with_name("acme")));
}

/// The other direction: the names that the published pattern excludes are the model's set and
/// no others, so a name added to the schema alone, which the model accepts, fails here.
#[test]
fn the_published_index_name_pattern_excludes_only_the_reserved_names_of_the_model() {
    let schema = published("config.schema.json");
    let pattern = schema["$defs"]["IndexName"]["pattern"].as_str().unwrap();
    let head = "^(?!(";
    let tail = ")(?![\\s\\S]))";
    let excluded = pattern
        .strip_prefix(head)
        .and_then(|rest| rest.split_once(tail))
        .map(|(names, _)| names)
        .unwrap_or_else(|| panic!("the IndexName pattern changed shape: {pattern}"));
    let mut got: Vec<&str> = excluded.split('|').collect();
    got.sort_unstable();
    let mut want = slopvac_model::RESERVED_NAMESPACES.to_vec();
    want.sort_unstable();
    assert_eq!(got, want, "{pattern}");
}
