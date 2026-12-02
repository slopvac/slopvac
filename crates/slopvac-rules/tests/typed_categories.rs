//! `RuleSet::from_categories` loads categories built in code through the path files take.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use std::path::PathBuf;

use slopvac_model::{AiSignal, CategoryId, NonEmptyString, PackId, Severity};
use slopvac_rules::{
    AiSignalSource, Category, Citation, CompileOptions, Example, LoadErrorKind, LocalRuleId, Match,
    Pcre2Pattern, Rule, RuleSet, Scope, SubstitutionMatch, Substitutions, UniqueVec,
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
        &PackId::new("core").unwrap(),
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
