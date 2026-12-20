//! A plugin pattern that scans a long run inside one counted step is refused at load
//! (threat-model.md, X1). The match limit counts such a scan as one step, so one call could
//! cost time quadratic in the text: each bead example below returned no match after 27 to
//! 28 s on 256 KiB of letters, on the JIT and the interpreter alike. The core pack's patterns
//! are trusted and load as before.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]
#![allow(missing_docs, reason = "test crate: nothing public to document")]

use std::path::PathBuf;

use rstest::rstest;
use serde_json::{Value, json};
use slopvac_model::PackId;
use slopvac_rules::{
    CompileOptions, LoadErrorKind, LoadErrors, RuleSet, ScanConstruct, UncheckedSyntax,
};

fn category(matches: &[Value]) -> (PathBuf, String) {
    let rules: Vec<Value> = matches
        .iter()
        .enumerate()
        .map(|(i, m)| {
            json!({
                "id": format!("r{i}"), "name": "N", "message": "m",
                "match": m,
                "citation": {"source": "s"},
            })
        })
        .collect();
    let category = json!({
        "schema_version": 3, "id": "c", "title": "C", "description": "d",
        "rules": rules,
    });
    (PathBuf::from("c.json"), category.to_string())
}

fn load(matches: &[Value], options: &CompileOptions) -> Result<RuleSet, LoadErrors> {
    RuleSet::from_sources(
        &PackId::new("acme").expect("pack id"),
        [category(matches)],
        options,
    )
}

fn pattern(source: &str) -> Value {
    json!({"kind": "pattern", "pattern": source})
}

#[rstest]
// The bead writes the lookahead case with a leading `(*NO_AUTO_POSSESS)`, which every compile
// sets already. A substitution key cannot lead with a verb, because the loader wraps each key in a
// group, so this case leaves it out; `the_bead_lookahead_with_its_verb_is_refused` keeps it.
#[case::lookahead(r"^[a-z]*(?=[a-z]*)[!?]", ScanConstruct::Lookaround, 7)]
#[case::possessive(r"^[a-z]*[a-z]*+[!?]", ScanConstruct::Possessive, 12)]
#[case::atomic(r"^[a-z]*(?>[a-z]*)[!?]", ScanConstruct::Atomic, 7)]
fn each_bead_example_is_refused_in_a_plugin_pattern(
    #[case] source: &str,
    #[case] construct: ScanConstruct,
    #[case] offset: usize,
    #[values(false, true)] jit: bool,
) {
    let options = CompileOptions {
        jit,
        ..CompileOptions::default()
    };
    for m in [
        pattern(source),
        json!({"kind": "substitution", "substitutions": {source: "x"}}),
    ] {
        let errors = load(&[m], &options).expect_err("the pattern is refused");
        let [error] = errors.errors() else {
            panic!("one error: {errors:?}");
        };
        assert_eq!(
            error.kind,
            LoadErrorKind::UnboundedScan { construct, offset }
        );
        assert_eq!(error.rule.as_deref(), Some("c.r0"));
        assert_eq!(error.kind.code(), Some("rules-pattern-unbounded-scan"));
        assert!(
            !error
                .kind
                .to_string()
                .contains("rules-pattern-unbounded-scan"),
            "{}",
            error.kind
        );
    }
}

#[test]
fn the_bead_lookahead_with_its_verb_is_refused() {
    let errors = load(
        &[pattern(r"(*NO_AUTO_POSSESS)^[a-z]*(?=[a-z]*)[!?]")],
        &CompileOptions::default(),
    )
    .expect_err("the pattern is refused");
    assert_eq!(
        errors.errors()[0].kind,
        LoadErrorKind::UnboundedScan {
            construct: ScanConstruct::Lookaround,
            offset: 25
        }
    );
}

#[test]
fn a_trusted_load_takes_the_same_patterns() {
    let options = CompileOptions {
        trusted_patterns: true,
        ..CompileOptions::default()
    };
    let set = load(
        &[
            pattern(r"^[a-z]*(?=[a-z]*)[!?]"),
            pattern(r"^[a-z]*[a-z]*+[!?]"),
            pattern(r"^[a-z]*(?>[a-z]*)[!?]"),
        ],
        &options,
    )
    .unwrap_or_else(|e| panic!("a trusted load takes them: {e}"));
    assert_eq!(set.rules().count(), 3);
}

/// Patterns as plugins write them: word lists, boundaries, bounded lookarounds, lazy
/// repeats, a possessive or atomic item without a long repeat, and long repeats outside any
/// lookaround or atomic group.
const ORDINARY: &[&str] = &[
    r"\b(?:leverage|synergy|paradigm shift)s?\b",
    r"\bin order to\b",
    r"(?<![\w-])very\s+(?:unique|important)\b",
    r"\b(?:it is|it's) (?:important|worth) (?:to note|noting) that\b",
    r"^\s*(?:#{1,6}\s*)?(?:So|But)\s*(?:why|what)\b[^.!?\n]{0,60}\?\s*$",
    r"\b\w+ly\b(?=\s{1,3}(?:the|a|an)\b)",
    r"(?<=\bthat\s{1,3})\w+",
    r"(?!\s{1,3}that\b)\bwhich\b",
    r"\bfoo(?=[a-z]*?bar)",
    r"(?>foo|bar)baz",
    r"\d{2}+:\d{2}",
    r"\b[A-Z][a-z]+(?:\s+[A-Z][a-z]+)+\b",
    r"(?i)\bdelve(?:s|d)?\b",
    r"[!?]{2,}",
    r"(?:—|--)\s*\w+",
];

#[test]
fn an_ordinary_plugin_corpus_still_loads() {
    let matches: Vec<Value> = ORDINARY.iter().map(|p| pattern(p)).collect();
    for jit in [false, true] {
        let options = CompileOptions {
            jit,
            ..CompileOptions::default()
        };
        let set = load(&matches, &options).unwrap_or_else(|e| panic!("the corpus loads: {e}"));
        assert_eq!(set.rules().count(), ORDINARY.len());
    }
}

/// Each way round the check that a review found, in PCRE2 syntax the check misread before. Each
/// loaded, or was refused as another construct, before its fix (red first), and each is refused
/// now as the case names.
#[rstest]
#[case::comment_before_possessive(r"[a-z]*(?#c)+!", LoadErrorKind::UnboundedScan { construct: ScanConstruct::Possessive, offset: 5 })]
#[case::comment_before_quantifier(r"(?=[a-z](?#c)*!)", LoadErrorKind::UnboundedScan { construct: ScanConstruct::Lookaround, offset: 0 })]
#[case::empty_quote_before_possessive(r"[a-z]*\Q\E+!", LoadErrorKind::UnboundedScan { construct: ScanConstruct::Possessive, offset: 5 })]
#[case::lone_end_quote_before_possessive(r"[a-z]*\E+!", LoadErrorKind::UnboundedScan { construct: ScanConstruct::Possessive, offset: 5 })]
#[case::extended_class(r"(?=(?[\p{L}])*!)", LoadErrorKind::UncheckedSyntax { syntax: UncheckedSyntax::ExtendedClass, offset: 3 })]
#[case::extended_class_ops(r"(?=(?[ \p{L} & \p{Lu} ])*!)", LoadErrorKind::UncheckedSyntax { syntax: UncheckedSyntax::ExtendedClass, offset: 3 })]
#[case::class_k_angle(r"(?=[\k<][a-z]*!)>", LoadErrorKind::UnboundedScan { construct: ScanConstruct::Lookaround, offset: 0 })]
#[case::class_g_brace(r"(?=[\g{][a-z]*!)}", LoadErrorKind::UnboundedScan { construct: ScanConstruct::Lookaround, offset: 0 })]
#[case::grapheme_counted(r"(?=\X{0,255}!)", LoadErrorKind::UnboundedScan { construct: ScanConstruct::Lookaround, offset: 0 })]
#[case::backreference_counted(r"(a+)(?=\1{0,255}!)", LoadErrorKind::UnboundedScan { construct: ScanConstruct::Lookaround, offset: 4 })]
#[case::extended_comment_paren("(?x)(?= # )\n [a-z]*)", LoadErrorKind::UncheckedSyntax { syntax: UncheckedSyntax::Extended, offset: 0 })]
#[case::extended_trivia_possessive(r"(?x)[a-z]* +", LoadErrorKind::UncheckedSyntax { syntax: UncheckedSyntax::Extended, offset: 0 })]
#[case::scoped_ungreedy(r"(?U:(?=[a-z]*?!))", LoadErrorKind::UncheckedSyntax { syntax: UncheckedSyntax::Ungreedy, offset: 0 })]
#[case::numbered_call(r"([a-z]*)(?=(?1)!)", LoadErrorKind::UncheckedSyntax { syntax: UncheckedSyntax::Call, offset: 11 })]
#[case::relative_call(r"([a-z]*)(?=(?-1)!)", LoadErrorKind::UncheckedSyntax { syntax: UncheckedSyntax::Call, offset: 11 })]
#[case::named_call(r"(?<w>[a-z]*)(?=(?&w)!)", LoadErrorKind::UncheckedSyntax { syntax: UncheckedSyntax::Call, offset: 15 })]
#[case::python_call(r"(?P<w>[a-z]*)(?=(?P>w)!)", LoadErrorKind::UncheckedSyntax { syntax: UncheckedSyntax::Call, offset: 16 })]
#[case::oniguruma_call(r"([a-z]*)(?=\g<1>!)", LoadErrorKind::UncheckedSyntax { syntax: UncheckedSyntax::Call, offset: 11 })]
#[case::oniguruma_quote_call(r"([a-z]*)(?=\g'1'!)", LoadErrorKind::UncheckedSyntax { syntax: UncheckedSyntax::Call, offset: 11 })]
#[case::recursion(r"(?=[a-z](?R)?)", LoadErrorKind::UncheckedSyntax { syntax: UncheckedSyntax::Call, offset: 8 })]
#[case::two_digit_octal(r"(?=\12{2}!)", LoadErrorKind::UncheckedSyntax { syntax: UncheckedSyntax::NumericEscape, offset: 3 })]
#[case::three_digit_octal(r"(?=\123{2}!)", LoadErrorKind::UncheckedSyntax { syntax: UncheckedSyntax::NumericEscape, offset: 3 })]
fn an_evasion_of_the_check_is_refused(#[case] source: &str, #[case] kind: LoadErrorKind) {
    let errors =
        load(&[pattern(source)], &CompileOptions::default()).expect_err("the pattern is refused");
    let [error] = errors.errors() else {
        panic!("one error: {errors:?}");
    };
    assert_eq!(error.kind, kind, "{source:?}");
}

/// Patterns that use the syntax the check reads, with every repeat given back step by step.
#[rstest]
#[case::comment(r"(?#(?=a*)b")]
#[case::comment_after_lazy(r"(?=[a-z]*(?#c)?!)")]
#[case::options_turned_off(r"(?-xU)(?=[a-z]*?!)")]
#[case::grapheme_once(r"(?=\X?!)")]
#[case::callout_double_quote(r#"(?C")(?x)")[a-z]*!"#)]
#[case::callout_brace(r"(?C{)(?U)})[a-z]*!")]
#[case::callout_doubled_delimiter(r"(?C'a'')(?x)')[a-z]*!")]
#[case::octal_leading_zero(r"(?=\012{2}!)")]
#[case::octal_in_class(r"(?=[\123]{2}!)")]
#[case::backreference_outside(r"(a+)\1*!")]
fn a_pattern_that_gives_back_its_repeats_loads(#[case] source: &str) {
    load(&[pattern(source)], &CompileOptions::default())
        .unwrap_or_else(|e| panic!("{source:?} loads: {e}"));
}
