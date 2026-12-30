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

use crate::common;

use common::{core_set, settings};
use slopvac_engine::{CORE_PLUGIN, Engine, Input, terms_rule_set};
use slopvac_model::{Document, PluginId};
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
    let casing = terms_rule_set(&PluginId::new(CORE_PLUGIN).unwrap()).unwrap();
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
        .map(|f| (f.rule_id().to_string(), f.matched_text().to_owned()))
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

// The terms open the sentence, so the `proper-noun` detector does not read them as a name
// and only the terms can exempt the match.
#[test]
fn a_hyphenated_capitalised_term_exempts_its_span() {
    let text = "Deep-Dive sessions are booked for the team.\n";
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
fn the_aws_well_architected_framework_term_produces_no_jargon_finding() {
    let text = "The AWS Well-Architected Framework guides the review.\n";
    let doc = lint(&engine(&["AWS Well-Architected Framework"]), text);
    assert!(!lexical_hit(&doc), "{:?}", hits(&doc));
}

// Every letter is lowercase, so only the space makes the term exempt.
#[test]
fn a_lowercase_multi_word_term_exempts_its_span() {
    let text = "The team ships seamless sync today.\n";
    assert!(has(&lint(&engine(&[]), text), LEXICON, "seamless"));
    let doc = lint(&engine(&["seamless sync"]), text);
    assert!(!lexical_hit(&doc), "{:?}", hits(&doc));
}

// The term opens the sentence here too.
#[test]
fn a_product_name_term_exempts_the_word_it_holds() {
    let text = "HPE Synergy hardware runs the cluster.\n";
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
    let casing = terms_rule_set(&PluginId::new(CORE_PLUGIN).unwrap()).unwrap();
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

/// Padding does not make a lowercase single word multi-word: it exempts nothing and the
/// notice lists the trimmed spelling.
#[rstest::rstest]
#[case::trailing("seamless ")]
#[case::leading(" seamless")]
fn a_padded_lowercase_term_exempts_nothing_and_is_reported(#[case] declared: &str) {
    let engine = engine(&[declared]);
    let doc = lint(&engine, "The upgrade is seamless \u{2014} until Monday.\n");
    assert!(has(&doc, LEXICON, "seamless"), "{:?}", hits(&doc));
    let notices = engine.term_notices();
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert_eq!(notices[0].data["terms"], serde_json::json!(["seamless"]));
}

/// A document-scope token rule on `Synergy`, with `terms` declared.
fn document_engine(terms: &[&str]) -> Engine {
    common::engine(&[common::tokens(
        "synergy",
        "Synergy",
        &serde_json::json!({"scope": "document"}),
    )])
    .with_term_entries(terms.iter().map(|t| term(t)).collect())
}

#[test]
fn a_term_is_not_assembled_across_blocks() {
    let engine = document_engine(&["HPE Synergy"]);
    let joined = lint(&engine, "The rack runs HPE Synergy.\n");
    assert!(!has(&joined, "synergy", "Synergy"), "{:?}", hits(&joined));
    let split = lint(&engine, "The vendor is HPE\n\nSynergy follows here.\n");
    assert!(has(&split, "synergy", "Synergy"), "{:?}", hits(&split));
}

#[test]
fn a_term_in_a_later_block_of_a_document_exempts_its_span() {
    let doc = lint(
        &document_engine(&["HPE Synergy"]),
        "First paragraph.\n\nThe rack runs HPE Synergy.\n",
    );
    assert!(!has(&doc, "synergy", "Synergy"), "{:?}", hits(&doc));
}

/// `es` is a plural only after s, x, z, ch or sh, so `Synergies` is no occurrence of a term
/// declared `Synergi`, and its jargon finding stays.
#[test]
fn an_invalid_plural_does_not_exempt_its_span() {
    let doc = lint(
        &engine(&["Synergi"]),
        "The teams found Synergies in the plan.\n",
    );
    assert!(has(&doc, JARGON, "Synergies"), "{:?}", hits(&doc));
}

#[test]
fn overlapping_terms_each_exempt_their_span() {
    let doc = lint(
        &engine(&["North HPE", "HPE Synergy"]),
        "The North HPE Synergy cluster is ready.\n",
    );
    assert!(!has(&doc, JARGON, "Synergy"), "{:?}", hits(&doc));
}

/// A capitalization finding covers the whole heading, so a term exempts it only when the
/// heading is the term and nothing more.
#[test]
fn a_heading_that_is_only_the_term_is_exempt_from_capitalization() {
    let rule = common::rule(
        "title-case",
        &serde_json::json!({"kind": "capitalization", "style": "sentence", "allowed_words": []}),
        &serde_json::json!({"scope": "heading"}),
    );
    let engine = common::engine(&[rule]).with_term_entries(vec![term("Deep Dive Labs")]);
    let only = lint(&engine, "# Deep Dive Labs\n\nText.\n");
    assert!(
        !has(&only, "title-case", "Deep Dive Labs"),
        "{:?}",
        hits(&only)
    );
    let more = lint(&engine, "# Deep Dive Labs Overview Page\n\nText.\n");
    assert!(
        hits(&more).iter().any(|(id, _)| id.ends_with("title-case")),
        "{:?}",
        hits(&more)
    );
}

/// A token rule on `token` in `scope`, with `terms` declared.
fn scoped_engine(token: &str, scope: &str, terms: &[&str]) -> Engine {
    common::engine(&[common::tokens(
        "probe",
        token,
        &serde_json::json!({"scope": scope}),
    )])
    .with_term_entries(terms.iter().map(|t| term(t)).collect())
}

/// A raw rule reads source lines, but a term occurrence still lies within one block: the
/// cells of a table row are separate blocks.
#[test]
fn a_raw_term_is_not_assembled_across_table_cells() {
    let engine = scoped_engine("Synergy", "raw", &["HPE | Synergy", "HPE Synergy"]);
    let table = "| Vendor | Product |\n| --- | --- |\n| HPE | Synergy |\n";
    let doc = lint(&engine, table);
    assert!(has(&doc, "probe", "Synergy"), "{:?}", hits(&doc));
    let inside = lint(&engine, "The rack runs HPE Synergy.\n");
    assert!(!has(&inside, "probe", "Synergy"), "{:?}", hits(&inside));
}

/// The sentence split cuts `Yahoo! Finance` after the `!`, but the occurrence lies in one
/// block, so it still exempts the sentence-scope match inside it.
#[test]
fn a_term_that_spans_a_sentence_split_exempts_its_span() {
    let text = "Yahoo! Finance published the figures.\n";
    let bare = lint(&scoped_engine("Finance", "sentence", &[]), text);
    assert!(has(&bare, "probe", "Finance"), "{:?}", hits(&bare));
    let doc = lint(
        &scoped_engine("Finance", "sentence", &["Yahoo! Finance"]),
        text,
    );
    assert!(!has(&doc, "probe", "Finance"), "{:?}", hits(&doc));
}

/// The longer `Deep-Dive labs` matches `Deep-Dive Labs` with the wrong casing, so the casing
/// check flags it, and the exact shorter `Deep-Dive` at the same start still exempts its span.
#[test]
fn an_ineligible_longer_match_does_not_hide_an_exempt_shorter_one() {
    let doc = lint(
        &engine(&["Deep-Dive", "Deep-Dive labs"]),
        "The team booked Deep-Dive Labs sessions.\n",
    );
    assert!(
        has(&doc, "terms.casing", "Deep-Dive Labs"),
        "{:?}",
        hits(&doc)
    );
    assert!(!has(&doc, JARGON, "Deep-Dive"), "{:?}", hits(&doc));
}

/// The built-in terms exempt their spans even when no casing rule runs and no project
/// terms are set, and they never raise a notice.
#[test]
fn built_in_terms_exempt_without_the_casing_rule() {
    let engine = common::engine(&[common::tokens("probe", "Python", &serde_json::json!({}))]);
    let doc = lint(&engine, "Scripts run on Python today.\n");
    assert!(!has(&doc, "probe", "Python"), "{:?}", hits(&doc));
    assert_eq!(engine.term_notices(), Vec::new());
}

/// With a match inside each of `n` term occurrences, the containment lookup compares about
/// log n occurrences per match, not n.
#[test]
fn the_term_lookup_grows_with_the_matches_not_their_square() {
    let n: usize = 512;
    let engine = scoped_engine("Synergy", "document", &["HPE Synergy"]);
    let text = format!("{}\n", "HPE Synergy runs. ".repeat(n));
    let before = slopvac_engine::term_probes();
    let doc = lint(&engine, &text);
    let probes = slopvac_engine::term_probes() - before;
    assert!(!has(&doc, "probe", "Synergy"), "{:?}", hits(&doc));
    let bound = n * (n.ilog2() as usize + 2);
    assert!(probes <= bound, "{probes} probes for {n} matches");
}

/// A possessive ending stays outside the exempt span, so the built-in `API` does not hide the
/// plural-abbreviation finding on `API's`.
#[test]
fn a_possessive_ending_is_not_exempt() {
    let doc = lint(&engine(&[]), "The service has three API's for billing.\n");
    assert!(
        has(&doc, "plural-abbreviation", "API's"),
        "{:?}",
        hits(&doc)
    );
}

/// A plural ending is part of the occurrence, so a match that takes in the plural stays exempt.
#[test]
fn a_plural_ending_is_exempt() {
    let rule = common::rule(
        "plural",
        &serde_json::json!({"kind": "pattern", "pattern": "\\bDeep-Dives\\b"}),
        &serde_json::json!({}),
    );
    let text = "The team booked two Deep-Dives this week.\n";
    assert!(has(
        &lint(&common::engine(std::slice::from_ref(&rule)), text),
        "plural",
        "Deep-Dives"
    ));
    let engine = common::engine(&[rule]).with_term_entries(vec![term("Deep-Dive")]);
    let doc = lint(&engine, text);
    assert!(!has(&doc, "plural", "Deep-Dives"), "{:?}", hits(&doc));
}

/// A possessive ending stays outside the occurrence: a match that takes it in still fires,
/// while a match on the term's own words before it is still inside.
#[test]
fn a_term_before_a_possessive_ending_exempts_only_its_words() {
    let pattern = |id: &str, pattern: &str| {
        let matcher = serde_json::json!({"kind": "pattern", "pattern": pattern});
        common::rule(id, &matcher, &serde_json::json!({}))
    };
    let rules = [
        pattern("possessive", "\\bHPE Synergy's"),
        pattern("name", "\\bHPE Synergy\\b"),
    ];
    let text = "The HPE Synergy's fans are loud.\n";
    let bare = lint(&common::engine(&rules), text);
    assert!(has(&bare, "name", "HPE Synergy"), "{:?}", hits(&bare));
    let engine = common::engine(&rules).with_term_entries(vec![term("HPE Synergy")]);
    let doc = lint(&engine, text);
    assert!(has(&doc, "possessive", "HPE Synergy's"), "{:?}", hits(&doc));
    assert!(!has(&doc, "name", "HPE Synergy"), "{:?}", hits(&doc));
}

/// A raw rule reads fenced code, which has no prose projection, so a declared term there
/// exempts its span as it does in prose, and a term never spans two blocks.
#[rstest::rstest]
#[case::inside_fenced_code("HPE Synergy", "```\nThe rack runs HPE Synergy.\n```\n", false)]
#[case::mixed_case_in_fenced_code("HPE Synergy", "```text\nuse hpe synergy here\n```\n", false)]
#[case::outside_any_term("HPE Synergy", "```\nThe rack runs Synergy.\n```\n", true)]
#[case::in_prose_after_code("HPE Synergy", "```\ncode\n```\n\nThe rack runs HPE Synergy.\n", false)]
// The spelling holds the closing fence, so a scan of the whole source would find it here.
#[case::same_block_holds_the_spelling(
    "HPE\n```\nSynergy",
    "````\nHPE\n```\nSynergy\n````\n",
    false
)]
#[case::crossing_from_code_into_next_block("HPE\n```\nSynergy", "```\nHPE\n```\nSynergy\n", true)]
fn a_raw_rule_exempts_a_declared_term_in_fenced_code(
    #[case] spelling: &str,
    #[case] text: &str,
    #[case] fires: bool,
) {
    let mut entry = term(spelling);
    entry.ignore_case = true;
    let engine = common::engine(&[common::tokens(
        "probe",
        "Synergy",
        &serde_json::json!({"scope": "raw"}),
    )])
    .with_term_entries(vec![entry]);
    let doc = lint(&engine, text);
    assert_eq!(has(&doc, "probe", "Synergy"), fires, "{:?}", hits(&doc));
}

/// Front matter is stripped before the parse and leaves no block, so the index does not cover
/// it and a term there exempts nothing (plugins.md section 6).
#[test]
fn a_raw_rule_gets_no_exemption_in_front_matter() {
    let engine = common::engine(&[common::tokens(
        "probe",
        "Synergy",
        &serde_json::json!({"scope": "raw"}),
    )])
    .with_term_entries(vec![term("HPE Synergy")]);
    let doc = lint(&engine, "---\ntitle: HPE Synergy\n---\n\nPlain text.\n");
    assert!(has(&doc, "probe", "Synergy"), "{:?}", hits(&doc));
}

/// HTML `<pre>` is not exempt, in an `.html` source or in an HTML block of a Markdown source
/// (lead ruling on bead 8l4.8.20). Markdown fenced and indented code and rST code blocks are.
#[rstest::rstest]
#[case::html_plain_pre(true, "<pre> The rack runs HPE Synergy here </pre>\n", true)]
#[case::html_pre_with_a_script(true, "<pre><script> HPE Synergy </script></pre>\n", true)]
#[case::html_script_outside_any_pre(true, "<script> HPE Synergy </script>\n", true)]
#[case::md_html_plain_pre(false, "<pre>\nThe rack runs HPE Synergy here\n</pre>\n", true)]
#[case::md_html_pre_with_a_script(false, "<pre><script> HPE Synergy </script></pre>\n", true)]
#[case::html_pre_between_paragraphs_on_one_line(
    true,
    "<p>Before</p><pre> HPE Synergy </pre><p>After</p>\n",
    true
)]
#[case::md_html_block_pre_between_paragraphs(
    false,
    "<div><p>Before</p><pre> HPE Synergy </pre><p>After</p></div>\n",
    true
)]
#[case::html_script_inside_a_paragraph(
    true,
    "<p>Before <script> HPE Synergy </script> after</p>\n",
    true
)]
#[case::html_style_without_spaces_around_it(
    true,
    "<p>Before<style> HPE Synergy </style>after</p>\n",
    true
)]
#[case::md_html_block_script_inside_a_paragraph(
    false,
    "<p>Before <script> HPE Synergy </script> after</p>\n",
    true
)]
#[case::html_term_in_prose(true, "<p>The rack runs HPE Synergy here</p>\n", false)]
#[case::html_term_in_second_paragraph_on_line(true, "<p>Before</p><p> HPE Synergy </p>\n", false)]
#[case::md_inline_html_span(false, "Run <span> HPE Synergy </span> now.\n", false)]
#[case::md_emphasis(false, "Run **HPE Synergy** now.\n", false)]
#[case::md_fenced(false, "```\nThe rack runs HPE Synergy here\n```\n", false)]
#[case::md_indented(false, "Text.\n\n    The rack runs HPE Synergy here\n", false)]
fn a_raw_rule_exempts_a_term_in_code_but_not_in_html_pre(
    #[case] html: bool,
    #[case] text: &str,
    #[case] fires: bool,
) {
    let mut entry = term("HPE Synergy");
    entry.ignore_case = true;
    let engine = common::engine(&[common::tokens(
        "probe",
        "Synergy",
        &serde_json::json!({"scope": "raw"}),
    )])
    .with_term_entries(vec![entry]);
    let input = if html {
        Input::html("page.html", text)
    } else {
        Input::markdown("a.md", text)
    };
    let doc = engine.lint(&input).unwrap();
    assert_eq!(has(&doc, "probe", "Synergy"), fires, "{:?}", hits(&doc));
}

/// A fence that the parser lifts out of an HTML block is Markdown code and exempt, and an
/// occurrence that crosses from the prose before it into the fence is not.
#[rstest::rstest]
#[case::inside_the_lifted_fence(
    "HPE Synergy",
    "<div>\nBefore\n```\nThe rack runs HPE Synergy\n```\nAfter\n</div>\n",
    false
)]
#[case::crossing_from_prose_into_the_lifted_fence(
    "HPE\n```\nSynergy",
    "<div>\nHPE\n```\nSynergy\n```\nAfter\n</div>\n",
    true
)]
fn a_raw_rule_exempts_a_term_in_a_fence_lifted_out_of_an_html_block(
    #[case] spelling: &str,
    #[case] text: &str,
    #[case] fires: bool,
) {
    let mut entry = term(spelling);
    entry.ignore_case = true;
    let engine = common::engine(&[common::tokens(
        "probe",
        "Synergy",
        &serde_json::json!({"scope": "raw"}),
    )])
    .with_term_entries(vec![entry]);
    let doc = lint(&engine, text);
    assert_eq!(has(&doc, "probe", "Synergy"), fires, "{:?}", hits(&doc));
}

/// The lines on which the raw probe `Synergy` fires in the rST `source`, with the term
/// `HPE Synergy` declared and `options` as the interpreter.
fn rst_probe_lines(options: slopvac_engine::rst::RstOptions, source: &str) -> Vec<usize> {
    let mut entry = term("HPE Synergy");
    entry.ignore_case = true;
    let engine = common::engine(&[common::tokens(
        "probe",
        "Synergy",
        &serde_json::json!({"scope": "raw"}),
    )])
    .with_term_entries(vec![entry])
    .with_rst(options);
    let doc = engine.lint(&Input::rst("a.rst", source)).unwrap();
    doc.findings
        .iter()
        .filter(|f| f.rule_id().to_string().ends_with("probe"))
        .map(|f| f.start().line())
        .collect()
}

const RST_FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/rst");

/// An rST code block, a literal block, a doctest and code in a list or with options are
/// exempt (the doctest holds a term, and the comment right after it is the control), with their lines from the real driver, which docutils 0.23.2 recorded in
/// `code.json`. Math and a comment are not. The fake interpreter prints the recorded output,
/// so the test needs no docutils.
#[cfg(unix)]
#[test]
fn a_raw_rule_exempts_a_term_in_rst_code_but_not_in_math() {
    use std::os::unix::fs::PermissionsExt as _;
    let source = std::fs::read_to_string(format!("{RST_FIXTURES}/code.rst.in")).unwrap();
    let dir = common::private_dir("rst-code");
    let python = dir.path().join("python");
    std::fs::write(
        &python,
        format!("#!/bin/sh\ncat >/dev/null\ncat '{RST_FIXTURES}/code.json'\n"),
    )
    .unwrap();
    std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut options = slopvac_engine::rst::RstOptions::default();
    options.interpreter = Some(python);
    assert_eq!(rst_probe_lines(options, &source), [9, 15]);
}

/// The same as the recorded run, through the interpreter on `PATH`.
#[test]
fn nightly_a_raw_rule_exempts_a_term_in_rst_code_but_not_in_math_live() {
    let Some(options) = common::live_rst_options() else {
        return;
    };
    let source = std::fs::read_to_string(format!("{RST_FIXTURES}/code.rst.in")).unwrap();
    assert_eq!(rst_probe_lines(options, &source), [9, 15]);
}

/// Three repeated doctest lines with no blank line. Docutils ends the quoted doctest at the
/// dedent and parses lines 2 and 3 as a second doctest, so a slice match alone cannot tell
/// lines 1-2 from 2-3; only the parser's own start line can. Every line is code.
#[test]
fn a_raw_rule_exempts_every_line_of_repeated_doctests_live() {
    let Some(options) = common::live_rst_options() else {
        return;
    };
    let source = "   >>> HPE Synergy\n>>> HPE Synergy\n>>> HPE Synergy\n";
    // Docutils 0.21 records no line for a doctest in a quote, so line 1 stays reported there:
    // an over-report, never a span that exempts the wrong line.
    let lines = rst_probe_lines(options, source);
    assert!(lines.is_empty() || lines == [1], "{lines:?}");
}

/// A literal block in a table cell has lines that the driver cannot confirm, so it is not
/// indexed and the term in it exempts nothing.
#[cfg(unix)]
#[test]
fn a_raw_rule_gets_no_exemption_in_an_unconfirmed_rst_code_block() {
    use std::os::unix::fs::PermissionsExt as _;
    let source = std::fs::read_to_string(format!("{RST_FIXTURES}/code-cell.rst.in")).unwrap();
    let dir = common::private_dir("rst-cell");
    let python = dir.path().join("python");
    std::fs::write(
        &python,
        format!("#!/bin/sh\ncat >/dev/null\ncat '{RST_FIXTURES}/code-cell.json'\n"),
    )
    .unwrap();
    std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut options = slopvac_engine::rst::RstOptions::default();
    options.interpreter = Some(python);
    assert_eq!(rst_probe_lines(options, &source), [6]);
}

/// The lines on which the rule `probe` for `Neighbor` fires in the rST `source` when it
/// excludes code blocks.
fn rst_neighbor_lines(options: slopvac_engine::rst::RstOptions, source: &str) -> Vec<usize> {
    let engine = common::engine(&[common::tokens(
        "probe",
        "Neighbor",
        &serde_json::json!({"exclude_blocks": ["code"]}),
    )])
    .with_rst(options);
    let doc = engine.lint(&Input::rst("a.rst", source)).unwrap();
    doc.findings
        .iter()
        .filter(|f| f.rule_id().to_string().ends_with("probe"))
        .map(|f| f.start().line())
        .collect()
}

/// A `code-block` directive in a grid-table cell is not a structural code block, as before
/// the term exemption: its lines cover the whole row, so a block over them would drop the
/// finding in the prose cell beside it. The recorded run is docutils 0.23.2's.
#[cfg(unix)]
#[test]
fn a_code_block_in_a_table_cell_does_not_hide_the_prose_beside_it() {
    use std::os::unix::fs::PermissionsExt as _;
    let source =
        std::fs::read_to_string(format!("{RST_FIXTURES}/code-directive-cell.rst.in")).unwrap();
    let dir = common::private_dir("rst-code-cell");
    let python = dir.path().join("python");
    std::fs::write(
        &python,
        format!("#!/bin/sh\ncat >/dev/null\ncat '{RST_FIXTURES}/code-directive-cell.json'\n"),
    )
    .unwrap();
    std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut options = slopvac_engine::rst::RstOptions::default();
    options.interpreter = Some(python);
    assert_eq!(rst_neighbor_lines(options, &source), [6]);
}

/// The same as the recorded run, through the interpreter on `PATH`.
#[test]
fn nightly_a_code_block_in_a_table_cell_does_not_hide_the_prose_beside_it_live() {
    let Some(options) = common::live_rst_options() else {
        return;
    };
    let source =
        std::fs::read_to_string(format!("{RST_FIXTURES}/code-directive-cell.rst.in")).unwrap();
    assert_eq!(rst_neighbor_lines(options, &source), [6]);
}
