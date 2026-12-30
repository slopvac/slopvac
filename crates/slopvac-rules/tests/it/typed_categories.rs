//! `RuleSet::from_categories` loads categories built in code through the path files take.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use std::path::PathBuf;

use slopvac_model::{AiSignal, CategoryId, NonEmptyString, PluginId, Severity};
use slopvac_rules::{
    AiSignalSource, AppliesTo, Case, Category, Citation, CompileOptions, ContextGate, Example,
    Exception, LoadErrorKind, LocalRuleId, Match, Pcre2Pattern, Rule, RuleSet, Scope, Slug,
    SubstitutionMatch, Substitutions, UniqueVec, WantRange,
};
use slopvac_text::TextType;

fn text(value: &str) -> NonEmptyString {
    NonEmptyString::new(value).unwrap()
}

fn rule(id: &str, from: &str, to: &str, examples: Vec<Example>) -> Rule {
    let entries = vec![(Pcre2Pattern::new(from).unwrap(), to.to_owned())];
    Rule {
        schema_version: None,
        id: LocalRuleId::new(id).unwrap(),
        name: text("n"),
        message: text("m"),
        what: None,
        why: None,
        severity: Severity::Warning,
        scope: Scope::Prose,
        text_type: TextType::Any,
        match_: Match::Substitution(SubstitutionMatch::new(
            Substitutions::new(entries).unwrap(),
            true,
        )),
        exclude_blocks: None,
        contexts: None,
        applies_to: None,
        exceptions: None,
        allowlist: None,
        examples: Some(examples),
        cases: None,
        fix: None,
        ai_signal: AiSignal::None,
        ai_signal_source: AiSignalSource::Unmeasured,
        citation: Citation::new(text("s"), None, None),
    }
}

fn category(id: &str, rules: Vec<Rule>) -> Category {
    Category::new(CategoryId::new(id).unwrap(), text("t"), text("d"), rules)
}

fn load(categories: Vec<(&str, Category)>) -> Result<RuleSet, slopvac_rules::LoadErrors> {
    RuleSet::from_categories(
        &PluginId::new("core").unwrap(),
        categories.into_iter().map(|(l, c)| (PathBuf::from(l), c)),
        &CompileOptions::default(),
    )
}

#[test]
fn a_typed_category_loads_and_matches() {
    let good = Example::new("Pick the colour.".into(), Some("Pick the color.".into()));
    let set = load(vec![(
        "generated",
        category("cat", vec![rule("hue", "colour", "color", vec![good])]),
    )])
    .unwrap();
    let loaded = &set.categories()[0];
    assert_eq!(loaded.file(), PathBuf::from("generated"));
    assert_eq!(set.len(), 1);
    let found = loaded.rules()[0].find_all("The Colour here.").unwrap();
    assert_eq!(found, vec![4..10]);
}

#[test]
fn an_example_that_disagrees_is_reported_under_the_label() {
    let bad = Example::new("Nothing to flag.".into(), None);
    let err = load(vec![(
        "generated",
        category("cat", vec![rule("hue", "colour", "color", vec![bad])]),
    )])
    .unwrap_err();
    let e = &err.errors()[0];
    assert_eq!(e.file, PathBuf::from("generated"));
    assert_eq!(e.rule.as_deref(), Some("cat.hue"));
    assert_eq!(e.line, None);
    assert!(matches!(
        e.kind,
        LoadErrorKind::BadExampleDoesNotMatch { index: 0, .. }
    ));
}

#[test]
fn a_category_id_used_twice_is_refused() {
    let err = load(vec![
        ("a", category("cat", vec![rule("x", "a", "b", vec![])])),
        ("b", category("cat", vec![rule("y", "c", "d", vec![])])),
    ])
    .unwrap_err();
    assert!(matches!(
        err.errors()[0].kind,
        LoadErrorKind::DuplicateCategory(_)
    ));
}

#[test]
fn substitutions_refuse_an_empty_list_and_a_repeated_key() {
    assert!(Substitutions::new(vec![]).is_err());
    let key = || Pcre2Pattern::new("a").unwrap();
    assert!(Substitutions::new(vec![(key(), "b".into()), (key(), "c".into())]).is_err());
}

#[test]
fn a_unique_list_refuses_a_repeat_and_a_short_list() {
    assert!(UniqueVec::<String>::new(vec!["a".into(), "a".into()]).is_err());
    assert!(UniqueVec::<String, 1>::new(vec![]).is_err());
    assert_eq!(
        UniqueVec::<String, 1>::new(vec!["a".into(), "b".into()])
            .unwrap()
            .as_slice(),
        ["a", "b"]
    );
}

/// A rule as a file writes it, with `patch` merged over its top-level keys.
fn rule_json(patch: &serde_json::Value) -> serde_json::Value {
    let mut rule = serde_json::json!({
        "id": "r",
        "name": "n",
        "message": "m",
        "match": {"kind": "substitution", "substitutions": {"colour": "color"}},
        "citation": {"source": "s"}
    });
    for (key, value) in patch.as_object().unwrap() {
        rule[key] = value.clone();
    }
    rule
}

fn judgement() -> serde_json::Value {
    serde_json::json!({"match": {"kind": "judgement", "question": "Is it clear?"}})
}

fn pattern() -> serde_json::Value {
    serde_json::json!({"match": {"kind": "pattern", "pattern": "colour"}})
}

fn merged(a: &serde_json::Value, b: &serde_json::Value) -> serde_json::Value {
    let mut out = a.clone();
    for (key, value) in b.as_object().unwrap() {
        out[key] = value.clone();
    }
    out
}

fn case(want: Option<slopvac_rules::Want>, contains: Option<Vec<NonEmptyString>>) -> Case {
    Case {
        input: "x".into(),
        want,
        contains,
        absent: None,
        note: None,
    }
}

/// Each check a rule file passes as it is read refuses the same value built in code. `valid`
/// loads through both entry points; `patch` breaks the file and `break_typed` the typed rule.
#[rstest::rstest]
#[case::applies_to_sets_nothing(
    serde_json::json!({}),
    serde_json::json!({"applies_to": {}}),
    |r: &mut Rule| r.applies_to = Some(AppliesTo { modes: None, genres: None }),
    "applies_to must set `modes` or `genres`",
    true
)]
#[case::contexts_set_nothing(
    serde_json::json!({}),
    serde_json::json!({"contexts": {}}),
    |r: &mut Rule| r.contexts = Some(ContextGate { only: None, skip: None }),
    "contexts must set `only` or `skip`",
    true
)]
#[case::empty_placeholders(
    pattern(),
    serde_json::json!({"match": {"kind": "pattern", "pattern": "colour", "placeholders": {}}}),
    |r: &mut Rule| match &mut r.match_ {
        // An empty map, read so the test names no map of a zero-sized value.
        Match::Pattern(p) => p.placeholders = Some(serde_json::from_str("{}").unwrap()),
        _ => unreachable!(),
    },
    "placeholders must name at least one",
    true
)]
#[case::a_range_with_no_bound(
    serde_json::json!({}),
    serde_json::json!({"cases": [{"input": "x", "want": {}}]}),
    |r: &mut Rule| r.cases = Some(vec![case(
        Some(slopvac_rules::Want::Range(WantRange { min: None, max: None })),
        None,
    )]),
    "a range needs `min` or `max`",
    // The file reads `want` as an untagged enum, which reports its own message.
    false
)]
#[case::an_empty_contains(
    serde_json::json!({}),
    serde_json::json!({"cases": [{"input": "x", "contains": []}]}),
    |r: &mut Rule| r.cases = Some(vec![case(None, Some(vec![]))]),
    "`contains` and `absent` need at least one string",
    true
)]
#[case::a_case_that_expects_nothing(
    serde_json::json!({}),
    serde_json::json!({"cases": [{"input": "x"}]}),
    |r: &mut Rule| r.cases = Some(vec![case(None, None)]),
    "a case needs `want`, `contains` or `absent`",
    true
)]
#[case::a_judgement_that_warns(
    judgement(),
    merged(&judgement(), &serde_json::json!({"severity": "warning"})),
    |r: &mut Rule| r.severity = Severity::Warning,
    "a judgement rule's severity must be `suggestion`",
    true
)]
#[case::a_judgement_with_exceptions(
    judgement(),
    merged(&judgement(), &serde_json::json!({"exceptions": [{"name": "quote"}]})),
    |r: &mut Rule| r.exceptions = Some(
        UniqueVec::new(vec![Exception::new(Slug::new("quote").unwrap(), None)]).unwrap(),
    ),
    "a judgement rule declares no exceptions",
    true
)]
#[case::a_judgement_with_cases(
    judgement(),
    merged(&judgement(), &serde_json::json!({"cases": [{"input": "x", "want": 0}]})),
    |r: &mut Rule| r.cases = Some(vec![case(Some(slopvac_rules::Want::Count(0)), None)]),
    "a judgement rule declares no cases",
    true
)]
fn a_check_on_read_refuses_the_typed_value_too(
    #[case] valid: serde_json::Value,
    #[case] patch: serde_json::Value,
    #[case] break_typed: fn(&mut Rule),
    #[case] message: &str,
    #[case] file_says_it: bool,
) {
    let doc = |rule: serde_json::Value| {
        serde_json::json!({
            "schema_version": 3, "id": "cat", "title": "t", "description": "d", "rules": [rule]
        })
        .to_string()
    };
    let from_file = |rule| {
        RuleSet::from_sources(
            &PluginId::new("core").unwrap(),
            [(PathBuf::from("cat.json"), doc(rule))],
            &CompileOptions::default(),
        )
    };
    from_file(rule_json(&valid)).unwrap();
    let file_err = from_file(rule_json(&patch)).unwrap_err();
    let LoadErrorKind::Parse(reason) = &file_err.errors()[0].kind else {
        panic!("the file is not refused on read: {file_err:?}");
    };
    assert_eq!(reason.contains(message), file_says_it, "{reason}");

    let mut typed: Rule = serde_json::from_value(rule_json(&valid)).unwrap();
    load(vec![("generated", category("cat", vec![typed.clone()]))]).unwrap();
    break_typed(&mut typed);
    let err = load(vec![("generated", category("cat", vec![typed]))]).unwrap_err();
    let [e] = err.errors() else {
        panic!("expected one error, got {err:?}");
    };
    assert_eq!(e.file, PathBuf::from("generated"));
    assert_eq!(e.rule.as_deref(), Some("cat.r"));
    assert_eq!(e.line, None);
    assert_eq!(e.kind, LoadErrorKind::Parse(message.to_owned()));
}
