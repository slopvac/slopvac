//! The loader reads and refuses the `pos` list of a pattern rule.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use std::path::PathBuf;

use serde_json::{Value, json};
use slopvac_model::PluginId;
use slopvac_rules::{CompileOptions, LoadErrorKind, LoadErrors, PennTag, PosNeighbour, RuleSet};

fn rule(matcher: &Value, examples: &Value) -> Value {
    json!({
        "id": "r", "name": "n", "message": "m",
        "match": matcher,
        "examples": examples,
        "citation": {"source": "s"}
    })
}

fn load(rule: &Value) -> Result<RuleSet, LoadErrors> {
    let category = json!({
        "schema_version": 3, "id": "c", "title": "t", "description": "d", "rules": [rule]
    });
    RuleSet::from_sources(
        &PluginId::new("acme").unwrap(),
        [(PathBuf::from("c.json"), category.to_string())],
        &CompileOptions::default(),
    )
}

fn only_verb(pos: &Value) -> Value {
    json!({
        "kind": "pattern",
        "pattern": r"\b(?<only>only)\s+(?<verb>[a-z]+s)\b",
        "pos": pos,
    })
}

#[test]
fn a_pattern_rule_with_pos_entries_loads() {
    let set = load(&rule(
        &only_verb(&json!([
            {"group": "verb", "tags": ["VBZ"]},
            {"group": "only", "token": "previous", "skip": ["RB"], "not_tags": ["VB", "MD"]},
        ])),
        &json!([]),
    ))
    .unwrap();
    let loaded = set.rules().next().unwrap();
    let entries = loaded.pos_conditions();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].group.as_str(), "verb");
    assert!(entries[0].accepts(PennTag::Vbz) && !entries[0].accepts(PennTag::Nns));
    assert_eq!(entries[1].token, Some(PosNeighbour::Previous));
    assert!(entries[1].skips(PennTag::Rb) && !entries[1].accepts(PennTag::Md));
    let found = loaded.find_pos_candidates("it only prints").unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].range, 3..14);
    assert_eq!(found[0].groups, [Some(8..14), Some(3..7)]);
}

#[test]
fn an_unset_group_has_no_range() {
    let set = load(&rule(
        &json!({
            "kind": "pattern",
            "pattern": r"(?:(?<adverb>very)\s+)?\b(?<verb>prints)\b",
            "pos": [{"group": "adverb", "tags": ["RB"]}],
        }),
        &json!([]),
    ))
    .unwrap();
    let found = set
        .rules()
        .next()
        .unwrap()
        .find_pos_candidates("it prints")
        .unwrap();
    assert_eq!(found[0].groups, [None]);
}

#[test]
fn a_rule_without_pos_entries_has_no_candidates() {
    let set = load(&rule(
        &json!({"kind": "pattern", "pattern": "prints"}),
        &json!([]),
    ))
    .unwrap();
    let loaded = set.rules().next().unwrap();
    assert_eq!(loaded.pos_conditions(), []);
    assert_eq!(loaded.find_pos_candidates("it prints").unwrap(), []);
}

#[test]
fn an_entry_that_names_a_group_the_pattern_lacks_is_refused() {
    for pattern in [
        r"\bonly\s+(?<verb>[a-z]+s)\b",
        r"\b(?<word>only)\s+(?<word>[a-z]+s)\b",
    ] {
        let matcher = json!({
            "kind": "pattern", "pattern": format!("(?J){pattern}"),
            "pos": [{"group": "word", "tags": ["VBZ"]}],
        });
        let errors = load(&rule(&matcher, &json!([]))).unwrap_err();
        let codes: Vec<_> = errors.errors().iter().map(|e| e.kind.code()).collect();
        assert_eq!(
            codes,
            [Some("rules-pos-group-unknown")],
            "{pattern}: {errors}"
        );
        assert!(matches!(
            &errors.errors()[0].kind,
            LoadErrorKind::PosGroupUnknown { group } if group == "word"
        ));
    }
}

#[test]
fn a_pos_key_on_another_kind_is_an_unknown_key() {
    let matcher = json!({
        "kind": "tokens", "tokens": ["prints"], "pos": [{"group": "g", "tags": ["VBZ"]}],
    });
    let errors = load(&rule(&matcher, &json!([]))).unwrap_err();
    assert!(
        matches!(&errors.errors()[0].kind, LoadErrorKind::UnknownKey { key, .. } if key == "pos"),
        "{errors}"
    );
}

#[test]
fn a_bad_example_must_match_the_pattern_and_a_good_one_is_left_to_the_cases() {
    let pos = json!([{"group": "verb", "tags": ["VBZ"]}]);
    // The good text matches the pattern, and only the tags keep it silent.
    let examples = json!([{"bad": "It only prints the plan.", "good": "It writes only reports."}]);
    assert!(load(&rule(&only_verb(&pos), &examples)).is_ok());
    let examples = json!([{"bad": "It prints the plan."}]);
    let errors = load(&rule(&only_verb(&pos), &examples)).unwrap_err();
    assert!(matches!(
        errors.errors()[0].kind,
        LoadErrorKind::BadExampleDoesNotMatch { index: 0, .. }
    ));
}
