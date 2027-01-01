//! The loader reads and refuses the `pos` list of a pattern rule.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use std::path::PathBuf;

use rstest::rstest;
use serde_json::{Value, json};
use slopvac_model::PluginId;
use slopvac_rules::{
    CompileOptions, LoadErrorKind, LoadErrors, PennTag, PosEntryRefusal, PosNeighbour, RuleSet,
};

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

/// The captures of a pattern with many groups are read only for group 0 and the entry's
/// group, so the candidates of a block hold no range of the other groups.
#[test]
fn a_candidate_reads_only_the_match_and_its_entry_groups() {
    let others = "()".repeat(256);
    let set = load(&rule(
        &json!({
            "kind": "pattern",
            "pattern": format!(r"\b(?<word>x){others}\b"),
            "pos": [{"group": "word", "tags": ["NN"]}],
        }),
        &json!([]),
    ))
    .unwrap();
    let loaded = set.rules().next().unwrap();
    let text = "x ".repeat(128);
    let before = slopvac_rules::group_reads();
    let found = loaded.find_pos_candidates(&text).unwrap();
    let reads = slopvac_rules::group_reads() - before;
    assert_eq!(found.len(), 128);
    assert_eq!(reads, 2 * 128);
    assert_eq!(
        found.iter().map(|c| c.range.clone()).collect::<Vec<_>>(),
        loaded.find_all(&text).unwrap()
    );
    assert!(found.iter().all(|c| c.groups == [Some(c.range.clone())]));
}

/// A document of 10 MB with a candidate of a pattern with 257 groups every 16 bytes. The
/// search reads group 0 and the entry's group of each match, and each candidate keeps one
/// range for its one entry, so the reads and the kept ranges grow with the matches alone.
#[test]
fn nightly_a_ten_megabyte_document_reads_and_keeps_two_groups_of_each_candidate() {
    let others = "()".repeat(256);
    let set = load(&rule(
        &json!({
            "kind": "pattern",
            "ignore_case": false,
            "pattern": format!(r"\b(?<word>x){others}\b"),
            "pos": [{"group": "word", "tags": ["NN"]}],
        }),
        &json!([]),
    ))
    .unwrap();
    let loaded = set.rules().next().unwrap();
    let line = "x yyyyyyyyyyyyy ";
    let words = 10 * 1024 * 1024 / line.len();
    let text = line.repeat(words);
    let before = slopvac_rules::group_reads();
    let found = loaded.find_pos_candidates(&text).unwrap();
    let reads = slopvac_rules::group_reads() - before;
    assert_eq!(found.len(), words);
    assert_eq!(reads, 2 * words);
    let kept: usize = found.iter().map(|c| c.groups.len()).sum();
    assert_eq!(kept, words);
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

/// A category file `c.<format>` whose one rule's `match` table sets `pos` to `pos`, and the
/// line and column of that `pos` key.
fn file_with_pos(format: &str, pos: &str) -> (PathBuf, String, (u32, u32)) {
    let text = match format {
        "json" => format!(
            "{{\"schema_version\": 3, \"id\": \"c\", \"title\": \"t\", \"description\": \"d\", \"rules\": [\n  {{\"id\": \"r\", \"name\": \"n\", \"message\": \"m\", \"citation\": {{\"source\": \"s\"}},\n   \"match\": {{\"kind\": \"pattern\", \"pattern\": \"\\\\b(?<w>only)\\\\b\",\n    \"pos\": {pos}}}}}\n]}}\n"
        ),
        "toml" => format!(
            "schema_version = 3\nid = \"c\"\ntitle = \"t\"\ndescription = \"d\"\n\n[[rules]]\nid = \"r\"\nname = \"n\"\nmessage = \"m\"\ncitation = {{ source = \"s\" }}\n\n[rules.match]\nkind = \"pattern\"\npattern = '\\b(?<w>only)\\b'\npos = {pos}\n"
        ),
        _ => format!(
            "schema_version: 3\nid: c\ntitle: t\ndescription: d\nrules:\n  - id: r\n    name: n\n    message: m\n    citation: {{source: s}}\n    match:\n      kind: pattern\n      pattern: '\\b(?<w>only)\\b'\n      pos: {pos}\n"
        ),
    };
    let at = match format {
        "json" => (4, 5),
        "toml" => (15, 1),
        _ => (13, 7),
    };
    (PathBuf::from(format!("c.{format}")), text, at)
}

/// Each entry that breaks the `pos` schema is refused with its own cause, at the rule's `pos`
/// key, in each file format. Its message is a text id of the core loader, with no code.
#[rstest]
#[case::tags_and_not_tags(
    r#"[{"group": "w", "tags": ["VB"], "not_tags": ["NN"]}]"#,
    r#"[{ group = "w", tags = ["VB"], not_tags = ["NN"] }]"#,
    PosEntryRefusal::TestCount
)]
#[case::neither_test(
    r#"[{"group": "w"}]"#,
    r#"[{ group = "w" }]"#,
    PosEntryRefusal::TestCount
)]
#[case::skip_without_token(
    r#"[{"group": "w", "skip": ["RB"], "tags": ["VB"]}]"#,
    r#"[{ group = "w", skip = ["RB"], tags = ["VB"] }]"#,
    PosEntryRefusal::SkipWithoutToken
)]
#[case::unknown_tag(
    r#"[{"group": "w", "tags": ["XX"]}]"#,
    r#"[{ group = "w", tags = ["XX"] }]"#,
    PosEntryRefusal::TagUnknown
)]
fn a_broken_entry_is_refused_with_its_cause_at_the_pos_key(
    #[case] flow: &str,
    #[case] toml: &str,
    #[case] want: PosEntryRefusal,
    #[values("json", "toml", "yaml")] format: &str,
) {
    let pos = if format == "toml" { toml } else { flow };
    let (path, text, (line, column)) = file_with_pos(format, pos);
    let errors = RuleSet::from_sources(
        &PluginId::new("acme").unwrap(),
        [(path, text)],
        &CompileOptions::default(),
    )
    .unwrap_err();
    let [error] = errors.errors() else {
        panic!("{format}: one error expected: {errors}");
    };
    assert!(
        matches!(&error.kind, LoadErrorKind::PosEntry { refusal, .. } if *refusal == want),
        "{format}: {error}"
    );
    assert_eq!(error.kind.code(), None, "{format}");
    assert_eq!(
        (error.line, error.column),
        (Some(line), Some(column)),
        "{format}: {error}"
    );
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
