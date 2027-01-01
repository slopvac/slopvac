//! A plugin whose rules set `pos` must declare the API that added it.
#![allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use std::fs;

use slopvac_model::ApiVersion;
use slopvac_plugin_loader::{
    DirSource, LoadedPlugin, MANIFEST_FILE, PluginLoadError, RuleFault, Source,
};

const PLAIN_RULE: &str = r#"{
  "id": "plain",
  "name": "n", "message": "m", "citation": {"source": "s"}, "examples": [],
  "match": {"kind": "pattern", "pattern": "\\bplain\\b"}
}"#;

const POS_RULE: &str = r#"{
  "id": "tagged",
  "name": "n", "message": "m", "citation": {"source": "s"}, "examples": [],
  "match": {"kind": "pattern", "pattern": "\\b(?<verb>[a-z]+s)\\b",
            "pos": [{"group": "verb", "tags": ["VBZ"]}]}
}"#;

/// A data plugin at `api` with one category file, `c.json`, that holds `rules` in order: the
/// `id` of the first rule is on line 4 and each rule takes five lines.
fn plugin(api: u32, rules: &[&str]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let manifest = format!(
        "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\nslopvac_api = {api}\nkind = \"data\"\n\n[provides]\ncategories = [\"c.json\"]\n"
    );
    let category = format!(
        "{{\"schema_version\": 3, \"id\": \"c\", \"title\": \"t\", \"description\": \"d\",\n\"rules\": [\n{}\n]}}\n",
        rules.join(",\n")
    );
    fs::write(dir.path().join(MANIFEST_FILE), manifest).unwrap();
    fs::write(dir.path().join("c.json"), category).unwrap();
    dir
}

fn load(dir: &tempfile::TempDir) -> Result<LoadedPlugin, PluginLoadError> {
    LoadedPlugin::load(&DirSource::new(dir.path()), Source::Data)
}

#[test]
fn this_host_implements_the_api_that_added_pos() {
    assert!(ApiVersion::SUPPORTED.contains(&ApiVersion::POS));
    assert!(ApiVersion::highest_supported().get() >= ApiVersion::POS);
}

#[test]
fn a_plugin_at_an_earlier_api_whose_rule_sets_pos_is_refused_at_that_rule() {
    let dir = plugin(ApiVersion::POS - 1, &[PLAIN_RULE, POS_RULE]);

    let error = load(&dir).unwrap_err();

    assert_eq!(error.code(), Some("plugin-api-too-low"), "{error}");
    let PluginLoadError::Rules { problems } = &error else {
        panic!("expected a rules refusal: {error:?}");
    };
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].file, "c.json");
    assert_eq!(problems[0].line, Some(9));
    assert_eq!(
        problems[0].fault,
        RuleFault::PosNeedsApi {
            declared: ApiVersion::POS - 1,
            needed: ApiVersion::POS,
        }
    );
}

/// Every API this host implements from the one that added `pos` on loads a `pos` rule.
#[test]
fn a_plugin_that_declares_the_pos_api_loads_its_pos_rule() {
    let apis: Vec<u32> = ApiVersion::SUPPORTED
        .into_iter()
        .filter(|&api| api >= ApiVersion::POS)
        .collect();
    assert_ne!(apis, Vec::<u32>::new());
    for api in apis {
        let dir = plugin(api, &[PLAIN_RULE, POS_RULE]);

        let loaded = load(&dir).unwrap();

        assert_eq!(loaded.rules().len(), 2, "at API {api}");
    }
}

#[test]
fn a_plugin_at_an_earlier_api_without_pos_still_loads() {
    let dir = plugin(ApiVersion::POS - 1, &[PLAIN_RULE]);

    assert_eq!(load(&dir).unwrap().rules().len(), 1);
}
