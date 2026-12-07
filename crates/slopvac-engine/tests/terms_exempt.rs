//! Declared terms exempt their spans from lexical rules (bead 8l4.8.13). A term that holds an
//! uppercase letter or a space hides a lexical finding whose match lies wholly inside one of
//! its accepted occurrences. Casing, metric and partly overlapping findings still fire, and a
//! lowercase single-word project term exempts nothing and is reported once.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![allow(missing_docs, reason = "test crate: nothing public to document")]

mod common;

use common::{core_set, settings};
use slopvac_engine::{CORE_PACK, Engine, Input, terms_rule_set};
use slopvac_model::{Document, PackId};
use slopvac_terms::TermEntry;

fn term(text: &str) -> TermEntry {
    TermEntry {
        term: text.to_owned(),
        variants: Vec::new(),
        kind: None,
        ignore_case: false,
        case_sensitive: false,
    }
}

/// The core rules and the casing rule, with `terms` as the project's terms.
fn engine(terms: &[&str]) -> Engine {
    let casing = terms_rule_set(&PackId::new(CORE_PACK).unwrap()).unwrap();
    Engine::new(vec![core_set(), casing], settings())
        .unwrap()
        .with_term_entries(terms.iter().map(|t| term(t)).collect())
}

fn lint(engine: &Engine, text: &str) -> Document {
    engine.lint(&Input::markdown("a.md", text)).unwrap()
}

/// `(rule id, matched text)` of each finding.
fn hits(doc: &Document) -> Vec<(String, String)> {
    doc.findings
        .iter()
        .map(|f| (f.rule_id.to_string(), f.matched_text.clone()))
        .collect()
}

fn has(doc: &Document, rule: &str, matched: &str) -> bool {
    hits(doc)
        .iter()
        .any(|(id, m)| id.ends_with(rule) && m.eq_ignore_ascii_case(matched))
}

const JARGON: &str = "business-jargon";
const LEXICON: &str = "slop-lexicon";

/// Whether the jargon or the lexicon rule flagged the document.
fn lexical_hit(doc: &Document) -> bool {
    hits(doc)
        .iter()
        .any(|(id, _)| id.ends_with(JARGON) || id.ends_with(LEXICON))
}

#[test]
fn a_hyphenated_capitalised_term_exempts_its_span() {
    let text = "The team booked Deep-Dive sessions.\n";
    assert!(has(&lint(&engine(&[]), text), JARGON, "Deep-Dive"));
    let doc = lint(&engine(&["Deep-Dive"]), text);
    assert!(!lexical_hit(&doc), "{:?}", hits(&doc));
}

// The jargon pattern carves out `Well-Architected` itself, so these two pass without the
// exemption too. They keep the terms from bringing a finding back.
#[test]
fn the_well_architected_term_produces_no_jargon_finding() {
    let doc = lint(
        &engine(&["Well-Architected"]),
        "The review follows Well-Architected guidance.\n",
    );
    assert!(!lexical_hit(&doc), "{:?}", hits(&doc));
}

#[test]
fn a_multi_word_term_exempts_its_span() {
    let text = "The AWS Well-Architected Framework guides the review.\n";
    let doc = lint(&engine(&["AWS Well-Architected Framework"]), text);
    assert!(!lexical_hit(&doc), "{:?}", hits(&doc));
}

#[test]
fn a_product_name_term_exempts_the_word_it_holds() {
    let text = "The cluster runs on HPE Synergy hardware.\n";
    assert!(has(&lint(&engine(&[]), text), JARGON, "Synergy"));
    let doc = lint(&engine(&["HPE Synergy"]), text);
    assert!(!has(&doc, JARGON, "Synergy"), "{:?}", hits(&doc));
}

#[test]
fn casing_still_flags_a_miscased_term_and_its_jargon_stays() {
    let doc = lint(
        &engine(&["Well-Architected"]),
        "The review follows well-architected guidance.\n",
    );
    assert!(
        has(&doc, "terms.casing", "well-architected"),
        "{:?}",
        hits(&doc)
    );
    assert!(has(&doc, JARGON, "architected"), "{:?}", hits(&doc));
}

#[test]
fn a_capitalised_term_does_not_exempt_its_lowercase_slop_word() {
    let doc = lint(
        &engine(&["Seamless"]),
        "The upgrade is seamless for every team.\n",
    );
    assert!(has(&doc, "terms.casing", "seamless"), "{:?}", hits(&doc));
    assert!(has(&doc, LEXICON, "seamless"), "{:?}", hits(&doc));
}

#[test]
fn a_sentence_length_finding_on_a_sentence_with_a_term_still_fires() {
    let long = format!(
        "The Well-Architected review {} ends here.\n",
        "covers one more careful point and".repeat(6)
    );
    let doc = lint(&engine(&["Well-Architected"]), &long);
    assert!(
        hits(&doc)
            .iter()
            .any(|(id, _)| id.ends_with("sentence-length")),
        "{:?}",
        hits(&doc)
    );
}

#[test]
fn a_lowercase_single_word_term_exempts_nothing_and_is_reported() {
    let engine = engine(&["seamless", "Zorblax"]);
    let doc = lint(&engine, "The upgrade is seamless for every team.\n");
    assert!(has(&doc, LEXICON, "seamless"), "{:?}", hits(&doc));
    let notices = engine.term_notices();
    assert_eq!(notices.len(), 1, "{notices:?}");
    let notice = &notices[0];
    assert_eq!(notice.code.as_str(), "term-exemption-refused");
    assert_eq!(notice.level, slopvac_model::NoticeLevel::Info);
    assert_eq!(notice.data["terms"], serde_json::json!(["seamless"]));
}

#[test]
fn built_in_lowercase_terms_are_not_reported() {
    assert_eq!(engine(&["Zorblax"]).term_notices(), Vec::new());
}

/// An `ignore_case` term exempts an occurrence only when both the declared spelling and the
/// text pass the guard, so no casing of a lowercase single word is exempt.
#[rstest::rstest]
#[case::declared_lowercase("seamless", "Seamless upgrades help every team.\n", "Seamless")]
#[case::declared_capitalised("Seamless", "The upgrade is seamless for every team.\n", "seamless")]
fn an_ignore_case_term_does_not_exempt_a_lowercase_single_word(
    #[case] declared: &str,
    #[case] text: &str,
    #[case] matched: &str,
) {
    let casing = terms_rule_set(&PackId::new(CORE_PACK).unwrap()).unwrap();
    let engine = Engine::new(vec![core_set(), casing], settings())
        .unwrap()
        .with_term_entries(vec![TermEntry {
            ignore_case: true,
            ..term(declared)
        }]);
    let doc = lint(&engine, text);
    assert!(has(&doc, LEXICON, matched), "{:?}", hits(&doc));
}

#[test]
fn a_finding_that_only_partly_overlaps_a_term_still_fires() {
    let doc = lint(
        &engine(&["Art Gallery"]),
        "The museum shows state of the Art Gallery pieces.\n",
    );
    assert!(has(&doc, LEXICON, "state of the Art"), "{:?}", hits(&doc));
}
