//! The `ConfigSource` of a built-in style value validates against
//! `common.schema.json#/$defs/ConfigSource` and names the style file in the core as
//! `plugin:core/<path>` (docs/contract/config.md, section 1.4).
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
#![allow(missing_docs, reason = "an integration test crate has no public API")]

use std::fs;
use std::path::Path;

use rstest::rstest;
use serde_json::{Value, json};
use slopvac_config::{ConfigLayer, Presets};
use slopvac_plugin_loader::Packs;

const BASE: &str = "https://slopvac.github.io/slopvac/schemas/v3/";

/// A validator for `$defs/ConfigSource` of the committed common schema.
fn config_source() -> jsonschema::Validator {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/v3/common.schema.json");
    let common: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    let refs = jsonschema::Registry::new()
        .add(format!("{BASE}common.schema.json"), &common)
        .unwrap()
        .prepare()
        .unwrap();
    jsonschema::options()
        .with_registry(&refs)
        .build(&json!({ "$ref": format!("{BASE}common.schema.json#/$defs/ConfigSource") }))
        .unwrap()
}

#[rstest]
#[case::ste("ste")]
#[case::google("google")]
fn a_built_in_style_value_source_validates_and_names_the_core_file(#[case] name: &str) {
    let validator = config_source();
    let settings = Packs::core().unwrap().style(name).unwrap();
    assert!(!settings.is_empty(), "the style sets something");
    for setting in &settings {
        let source = serde_json::to_value(&setting.source).unwrap();
        let errors: Vec<String> = validator
            .iter_errors(&source)
            .map(|e| e.to_string())
            .collect();
        assert!(errors.is_empty(), "{source}: {errors:?}");
        assert_eq!(setting.source.layer, ConfigLayer::Style, "{source}");
        assert_eq!(
            setting.source.file.as_deref(),
            Some(format!("plugin:core/styles/{name}.toml").as_str()),
            "{source}"
        );
    }
}
