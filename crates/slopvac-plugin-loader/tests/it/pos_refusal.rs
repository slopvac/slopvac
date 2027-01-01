//! A plugin pack reports each `pos` refusal of its rules with a fixed reason of its own, never
//! the "does not parse" of a file that does not read, and never the file's text.
#![allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use std::fs;

use rstest::rstest;
use slopvac_model::ApiVersion;
use slopvac_plugin_loader::{
    DirSource, LoadedPlugin, MANIFEST_FILE, PluginLoadError, RuleFault, Source,
};
use slopvac_rules::PosEntryRefusal;

/// A data plugin at the API that added `pos`, whose one category file `c.json` holds one
/// pattern rule with the entries `pos`. The rule's `id` is on line 4 and its `pos` key on
/// line 7, column 5.
fn plugin(pos: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let manifest = format!(
        "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\nslopvac_api = {}\nkind = \"data\"\n\n[provides]\ncategories = [\"c.json\"]\n",
        ApiVersion::POS
    );
    let category = format!(
        "{{\"schema_version\": 3, \"id\": \"c\", \"title\": \"t\", \"description\": \"d\",\n\"rules\": [\n{{\n\"id\": \"r\",\n\"name\": \"n\", \"message\": \"m\", \"citation\": {{\"source\": \"s\"}}, \"examples\": [],\n\"match\": {{\"kind\": \"pattern\", \"pattern\": \"\\\\b(?<w>only)\\\\b\",\n    \"pos\": {pos}}}\n}}\n]}}\n"
    );
    fs::write(dir.path().join(MANIFEST_FILE), manifest).unwrap();
    fs::write(dir.path().join("c.json"), category).unwrap();
    dir
}

/// The one problem of the refused load, with the error's code.
fn refusal(pos: &str) -> (Option<&'static str>, slopvac_plugin_loader::RuleProblem) {
    let dir = plugin(pos);
    let error = LoadedPlugin::load(&DirSource::new(dir.path()), Source::Data).unwrap_err();
    let code = error.code();
    let PluginLoadError::Rules { problems } = error else {
        panic!("expected a rules refusal: {error:?}");
    };
    let [problem] = <[_; 1]>::try_from(problems).unwrap();
    (code, problem)
}

#[test]
fn a_group_the_pattern_lacks_has_its_code_at_the_rule_and_no_group_name() {
    let (code, problem) = refusal(r#"[{"group": "secret", "tags": ["VB"]}]"#);

    assert_eq!(code, Some("rules-pos-group-unknown"));
    assert_eq!(problem.fault, RuleFault::PosGroupUnknown);
    assert_eq!(problem.fault.code(), Some("rules-pos-group-unknown"));
    assert_eq!((problem.file.as_str(), problem.line), ("c.json", Some(4)));
    assert!(!problem.fault.to_string().contains("secret"));
}

#[rstest]
#[case::tags_and_not_tags(
    r#"[{"group": "w", "tags": ["VB"], "not_tags": ["NN"]}]"#,
    PosEntryRefusal::TestCount
)]
#[case::neither_test(r#"[{"group": "w"}]"#, PosEntryRefusal::TestCount)]
#[case::skip_without_token(
    r#"[{"group": "w", "skip": ["RB"], "tags": ["VB"]}]"#,
    PosEntryRefusal::SkipWithoutToken
)]
#[case::unknown_tag(r#"[{"group": "w", "tags": ["SECRET"]}]"#, PosEntryRefusal::TagUnknown)]
fn a_broken_entry_has_its_fault_at_the_pos_key_and_no_code(
    #[case] pos: &str,
    #[case] want: PosEntryRefusal,
) {
    let (code, problem) = refusal(pos);

    assert_eq!(code, None);
    assert_eq!(problem.fault, RuleFault::PosEntry { refusal: want });
    assert_ne!(problem.fault, RuleFault::Parse);
    assert_eq!(
        (problem.file.as_str(), problem.line, problem.column),
        ("c.json", Some(7), Some(5))
    );
    assert!(!problem.fault.to_string().contains("SECRET"));
}
