//! Matching: scopes, position mapping, filters and exceptions.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![allow(
    clippy::allow_attributes_without_reason,
    reason = "TEMPORARY: burn-down in slopvac-8l4.3.50"
)]
#![allow(
    clippy::assert_is_empty,
    clippy::cloned_ref_to_slice_refs,
    clippy::single_range_in_vec_init
)]

use crate::common;

use common::{engine, id, matched, places, rule, tokens};
use rstest::rstest;
use serde_json::json;
use slopvac_engine::Input;
use slopvac_model::Severity;

fn lint(engine: &slopvac_engine::Engine, source: &str) -> slopvac_model::Document {
    engine.lint(&Input::markdown("a.md", source)).unwrap()
}

#[test]
fn a_match_reports_its_position_span_severity_and_message() {
    let e = engine(&[tokens("dull", "leverage", &json!({}))]);
    let doc = lint(&e, "Please leverage the tool.\n");
    assert_eq!(doc.findings.len(), 1);
    let f = &doc.findings[0];
    assert_eq!(*f.rule_id(), id("core:cat.dull"));
    assert_eq!(f.plugin().as_str(), "core");
    assert_eq!(f.category().as_str(), "cat");
    assert_eq!((f.start().line(), f.start().column()), (1, 8));
    let extent = f.extent().unwrap();
    assert_eq!((extent.span.start(), extent.span.end()), (7, 15));
    assert_eq!((extent.end.line(), extent.end.column()), (1, 16));
    assert_eq!(f.severity(), Severity::Warning);
    assert_eq!(f.message().as_str(), "Found leverage.");
    assert_eq!(f.matched_text(), "leverage");
}

#[test]
fn a_match_inside_markup_maps_to_the_source_bytes() {
    let e = engine(&[tokens("dull", "leverage", &json!({}))]);
    let doc = lint(&e, "Use **leverage** now.\n");
    let span = doc.findings[0].extent().unwrap().span;
    assert_eq!((span.start(), span.end()), (6, 14));
}

#[test]
fn inline_code_is_not_prose() {
    let e = engine(&[tokens("dull", "leverage", &json!({}))]);
    assert!(lint(&e, "Call `leverage` here.\n").findings.is_empty());
}

#[test]
fn front_matter_is_never_linted_and_lines_stay_absolute() {
    let e = engine(&[tokens("dull", "leverage", &json!({}))]);
    let doc = lint(&e, "---\ntitle: leverage\n---\n\nPlease leverage it.\n");
    assert_eq!(places(&doc), [("core:cat.dull".to_owned(), 5, 8)]);
}

#[test]
fn a_raw_rule_reads_front_matter() {
    let e = engine(&[rule(
        "raw",
        &json!({"kind": "tokens", "tokens": ["leverage"]}),
        &json!({"scope": "raw"}),
    )]);
    let doc = lint(&e, "---\ntitle: leverage\n---\n\nBody.\n");
    assert_eq!(places(&doc), [("core:cat.raw".to_owned(), 2, 8)]);
}

#[test]
fn a_heading_rule_reads_only_headings() {
    let e = engine(&[rule(
        "head",
        &json!({"kind": "tokens", "tokens": ["overview"]}),
        &json!({"scope": "heading"}),
    )]);
    let doc = lint(&e, "# Overview\n\nAn overview of it.\n");
    assert_eq!(places(&doc), [("core:cat.head".to_owned(), 1, 3)]);
}

#[rstest]
#[case::tight_list_item("Intro.\n\n- Please leverage it.\n- Other.\n", &[(3, 10)])]
#[case::loose_list_item("Intro.\n\n- Please leverage it.\n\n- Other.\n", &[(3, 10)])]
#[case::loose_item_paragraphs("- Please leverage it.\n\n  Then leverage it.\n", &[(1, 10), (3, 8)])]
#[case::block_quote("> Please leverage it.\n", &[(1, 10)])]
#[case::heading("# Leverage it\n", &[(1, 3)])]
fn a_paragraph_rule_reads_the_text_inside_list_items(
    #[case] source: &str,
    #[case] expected: &[(usize, usize)],
) {
    // Pins the decided behaviour (lead ruling 2026-12-12): list-item text is paragraph text,
    // as in the 2.x reference engine, and each paragraph of a loose item matches on its own.
    let e = engine(&[rule(
        "para",
        &json!({"kind": "tokens", "tokens": ["leverage"]}),
        &json!({"scope": "paragraph"}),
    )]);
    let found: Vec<_> = places(&lint(&e, source))
        .into_iter()
        .map(|(id, line, col)| {
            assert_eq!(id, "core:cat.para");
            (line, col)
        })
        .collect();
    assert_eq!(found, expected);
}

#[test]
fn a_match_of_only_white_space_keeps_its_text_in_the_message() {
    let e = engine(&[rule(
        "gap",
        &json!({"kind": "pattern", "pattern": "  "}),
        &json!({"message": "{match}"}),
    )]);
    let doc = lint(&e, "one  two\n");
    assert_eq!(doc.findings.len(), 1);
    let f = &doc.findings[0];
    let span = f.extent().unwrap().span;
    assert_eq!((span.start(), span.end()), (3, 5));
    assert_eq!(f.message().as_str(), "  ");
}

#[test]
fn a_sentence_rule_matches_inside_one_sentence() {
    // The pattern needs both words in one sentence. The words in two sentences do not match.
    let e = engine(&[rule(
        "pair",
        &json!({"kind": "pattern", "pattern": r"^Fast\b.*slow$"}),
        &json!({"scope": "sentence"}),
    )]);
    assert_eq!(lint(&e, "Fast and slow. Other text.\n").findings.len(), 0);
    assert_eq!(lint(&e, "Fast and slow\n").findings.len(), 1);
}

#[test]
fn a_document_rule_sees_text_across_blocks() {
    let e = engine(&[rule(
        "across",
        &json!({"kind": "pattern", "pattern": r"first one\. Second"}),
        &json!({"scope": "document"}),
    )]);
    let doc = lint(&e, "The first one.\n\nSecond block.\n");
    assert_eq!(doc.findings.len(), 1);
    let span = doc.findings[0].extent().unwrap().span;
    assert_eq!((span.start(), span.end()), (4, 22));
}

#[test]
fn text_type_limits_a_rule_to_matching_sentences() {
    let e = engine(&[rule(
        "proc",
        &json!({"kind": "tokens", "tokens": ["quickly"]}),
        &json!({"text_type": "procedural"}),
    )]);
    let doc = lint(
        &e,
        "Open the valve quickly.\n\nThe valve opens quickly in the summer heat.\n",
    );
    assert_eq!(matched(&doc), ["quickly"]);
    assert_eq!(doc.findings[0].start().line(), 1);
}

#[test]
fn a_document_rule_types_a_heading_from_its_own_sentence() {
    // A heading with no terminal punctuation ends a sentence: `Open the file` is procedural
    // on its own, and would read as descriptive merged into `One Open the file`.
    let e = engine(&[rule(
        "proc",
        &json!({"kind": "tokens", "tokens": ["Open"]}),
        &json!({"scope": "document", "text_type": "procedural"}),
    )]);
    let doc = lint(&e, "# One\n\n### Open the file\n");
    assert_eq!(places(&doc), [("core:cat.proc".to_owned(), 3, 5)]);
}

#[test]
fn a_typed_document_rule_finds_the_sentence_of_each_match_in_log_work() {
    // Every heading is a sentence of the document text and holds one match. A scan of the
    // sentences for each match compares about n * n / 2; a binary search compares about
    // log2(n) for each.
    let headings = 2000;
    let text = "# Open\n\n".repeat(headings);
    let e = engine(&[rule(
        "proc",
        &json!({"kind": "tokens", "tokens": ["Open"]}),
        &json!({"scope": "document", "text_type": "procedural"}),
    )]);
    let before = slopvac_engine::sentence_probes();
    let doc = lint(&e, &text);
    let probes = slopvac_engine::sentence_probes() - before;
    assert!(
        probes <= 16 * headings,
        "{probes} sentence probes for {headings} matches"
    );
    assert_eq!(doc.findings.len(), headings);
}

#[test]
fn nightly_a_document_rule_builds_no_sentence_the_blocks_already_hold() {
    // 60,000 headings of 7 bytes: the document may hold 118,036 sentences. The blocks hold
    // one each, and the document text reads those, so a document rule builds no more.
    let headings = 60_000;
    let text = "# Open\n".repeat(headings);
    let e = engine(&[rule(
        "doc",
        &json!({"kind": "tokens", "tokens": ["leverage"]}),
        &json!({"scope": "document"}),
    )]);
    let _ = slopvac_text::take_sentences_built();
    let doc = e.lint(&Input::markdown("a.md", &text));
    let built = slopvac_text::take_sentences_built();
    assert!(doc.is_ok(), "{:?}", doc.err());
    assert_eq!(built, headings);
}

#[test]
fn an_allowlist_entry_matches_without_regard_to_case() {
    let e = engine(&[rule(
        "dull",
        &json!({"kind": "tokens", "tokens": ["leverage"], "ignore_case": true}),
        &json!({"allowlist": ["Leverage"]}),
    )]);
    assert!(lint(&e, "A leverage point.\n").findings.is_empty());
}

#[test]
fn a_match_inside_an_allowlisted_phrase_is_skipped() {
    let e = engine(&[tokens(
        "dull",
        "leverage",
        &json!({"allowlist": ["financial leverage ratio"]}),
    )]);
    let doc = lint(&e, "The financial leverage ratio and a leverage point.\n");
    assert_eq!(doc.findings.len(), 1);
    assert_eq!(doc.findings[0].start().column(), 36);
}

/// A lexical rule checks each match against its multi-word allowlist entries as it finds
/// their occurrences, and stores no list of them. The test counts the lists built
/// (`test-counters`, per thread), not time.
#[test]
fn a_lexical_allowlist_streams_its_phrase_occurrences() {
    let e = engine(&[tokens(
        "dull",
        "leverage",
        &json!({"allowlist": ["financial leverage ratio", "leverage point"]}),
    )]);
    let source = format!(
        "{}\n",
        "The financial leverage ratio and a leverage point and leverage. ".repeat(20)
    );
    let before = slopvac_engine::allowlist_occurrence_lists();
    let found = lint(&e, &source).findings.len();
    let lists = slopvac_engine::allowlist_occurrence_lists() - before;
    assert_eq!(found, 20);
    assert_eq!(lists, 0);
}

#[test]
fn a_match_in_capitals_is_exempt_unless_the_rule_asks() {
    let e = engine(&[
        rule(
            "quiet",
            &json!({"kind": "tokens", "tokens": ["ensure"], "ignore_case": true}),
            &json!({}),
        ),
        rule(
            "loud",
            &json!({"kind": "tokens", "tokens": ["ensure"], "ignore_case": true, "match_all_caps": true}),
            &json!({}),
        ),
    ]);
    let doc = lint(&e, "ENSURE the build.\n");
    assert_eq!(places(&doc), [("core:cat.loud".to_owned(), 1, 1)]);
}

#[test]
fn a_substitution_names_its_replacement_and_offers_one_edit() {
    let e = engine(&[rule(
        "swap",
        &json!({"kind": "substitution", "substitutions": {"utilize": "use", "e\\.g\\.(?=,)": "for example"}}),
        &json!({"message": "Use {replacement} for {match}."}),
    )]);
    let doc = lint(&e, "We utilize it, e.g., here.\n");
    assert_eq!(doc.findings.len(), 2);
    assert_eq!(doc.findings[0].message().as_str(), "Use use for utilize.");
    let edit = &doc.findings[0].fix().unwrap().edits()[0];
    assert_eq!(
        (edit.span.start(), edit.span.end(), edit.text.as_str()),
        (3, 10, "use")
    );
    assert_eq!(
        doc.findings[1].message().as_str(),
        "Use for example for e.g.."
    );
}

#[test]
fn a_replacement_with_alternatives_offers_no_edit() {
    let e = engine(&[rule(
        "swap",
        &json!({"kind": "substitution", "substitutions": {"via": "by, or through"}}),
        &json!({}),
    )]);
    let doc = lint(&e, "Send it via mail.\n");
    assert_eq!(doc.findings.len(), 1);
    assert!(doc.findings[0].fix().is_none());
}

#[test]
fn a_rule_that_excludes_headings_is_silent_in_them() {
    let e = engine(&[tokens(
        "dull",
        "leverage",
        &json!({"exclude_blocks": ["heading"]}),
    )]);
    let doc = lint(&e, "# On leverage\n\nSome leverage.\n");
    assert_eq!(places(&doc), [("core:cat.dull".to_owned(), 3, 6)]);
}

#[test]
fn the_quotation_detector_drops_a_quoted_match() {
    let e = engine(&[tokens(
        "dull",
        "leverage",
        &json!({"exceptions": [{"name": "quotation", "detector": "quotation"}]}),
    )]);
    let doc = lint(&e, "Never say \"leverage\" here. Do leverage it.\n");
    assert_eq!(doc.findings.len(), 1);
    assert_eq!(doc.findings[0].start().column(), 31);
}

#[test]
fn an_exception_without_a_detector_does_not_drop_anything() {
    let e = engine(&[tokens(
        "dull",
        "leverage",
        &json!({"exceptions": [{"name": "quotation"}]}),
    )]);
    assert_eq!(lint(&e, "Never say \"leverage\".\n").findings.len(), 1);
}

#[test]
fn a_context_tag_named_as_a_detector_drops_findings_it_covers() {
    let e = engine(&[tokens(
        "dull",
        "leverage",
        &json!({"exceptions": [{"name": "requirement", "detector": "requirement"}]}),
    )]);
    let doc = lint(
        &e,
        "You must leverage the cache.\n\nWe leverage the cache.\n",
    );
    assert_eq!(places(&doc), [("core:cat.dull".to_owned(), 3, 4)]);
}

#[test]
fn a_context_gate_skips_and_selects_by_tag() {
    let skip = engine(&[tokens(
        "dull",
        "leverage",
        &json!({"contexts": {"skip": ["requirement"]}}),
    )]);
    let only = engine(&[tokens(
        "dull",
        "leverage",
        &json!({"contexts": {"only": ["requirement"]}}),
    )]);
    let text = "You must leverage the cache.\n\nWe leverage the cache.\n";
    assert_eq!(
        places(&lint(&skip, text)),
        [("core:cat.dull".to_owned(), 3, 4)]
    );
    assert_eq!(
        places(&lint(&only, text)),
        [("core:cat.dull".to_owned(), 1, 10)]
    );
}

#[test]
fn a_finding_lists_the_context_tags_that_cover_it() {
    let e = engine(&[tokens("dull", "leverage", &json!({}))]);
    let doc = lint(&e, "You must leverage the cache.\n");
    let tags: Vec<&str> = doc.findings[0]
        .contexts()
        .iter()
        .map(slopvac_model::ContextTag::as_str)
        .collect();
    assert!(tags.contains(&"requirement"), "{tags:?}");
    assert!(
        doc.contexts_seen
            .iter()
            .any(|t| t.as_str() == "requirement")
    );
}

#[test]
fn findings_sort_by_position_then_rule_id() {
    let e = engine(&[
        tokens("zeta", "leverage", &json!({})),
        tokens("alpha", "leverage", &json!({})),
        tokens("early", "Please", &json!({})),
    ]);
    let doc = lint(&e, "Please leverage it.\n");
    let order: Vec<_> = places(&doc).into_iter().map(|p| p.0).collect();
    assert_eq!(order, ["core:cat.early", "core:cat.alpha", "core:cat.zeta"]);
}

#[test]
fn crlf_line_endings_keep_byte_exact_columns() {
    let e = engine(&[tokens("dull", "leverage", &json!({}))]);
    let doc = lint(&e, "One.\r\n\r\nUse leverage.\r\n");
    assert_eq!(places(&doc), [("core:cat.dull".to_owned(), 3, 5)]);
    let span = doc.findings[0].extent().unwrap().span;
    assert_eq!((span.start(), span.end()), (12, 20));
}

/// The exclusive end of a finding as `(line, column)`, and its byte span.
fn extent(doc: &slopvac_model::Document) -> ((usize, usize), (usize, usize)) {
    let e = doc.findings[0].extent().unwrap();
    (
        (e.end.line(), e.end.column()),
        (e.span.start(), e.span.end()),
    )
}

#[test]
fn a_match_across_blocks_reports_its_exclusive_end_line_and_column() {
    let e = engine(&[rule(
        "across",
        &json!({"kind": "pattern", "pattern": r"first one\. Second"}),
        &json!({"scope": "document"}),
    )]);
    // The match ends after "Second" on line 3, so the end column is 7 (code points).
    assert_eq!(
        extent(&lint(&e, "The first one.\n\nSecond block.\n")),
        ((3, 7), (4, 22))
    );
    // CRLF: two bytes per break, and the end is still line 3, column 7.
    assert_eq!(
        extent(&lint(&e, "The first one.\r\n\r\nSecond block.\r\n")),
        ((3, 7), (4, 24))
    );
}

#[test]
fn an_end_column_counts_code_points_not_bytes() {
    let e = engine(&[rule(
        "across",
        &json!({"kind": "pattern", "pattern": r"first one\. S.cond"}),
        &json!({"scope": "document"}),
    )]);
    // "Ünï " is 6 bytes for 4 characters, and the "é" of line 3 takes two bytes.
    let doc = lint(&e, "Ünï first one.\n\nSécond block.\n");
    assert_eq!(
        extent(&doc),
        ((3, 7), (6, 6 + "first one.\n\nSécond".len()))
    );
}

#[test]
fn a_rule_that_excludes_list_items_is_silent_in_them() {
    let e = engine(&[tokens(
        "dull",
        "leverage",
        &json!({"exclude_blocks": ["list-item"]}),
    )]);
    let doc = lint(
        &e,
        "- Use leverage.\n  1. Nested leverage.\n\nOutside leverage.\n",
    );
    assert_eq!(places(&doc), [("core:cat.dull".to_owned(), 4, 9)]);
}

#[test]
fn a_rule_that_excludes_quotes_is_silent_in_them() {
    let e = engine(&[tokens(
        "dull",
        "leverage",
        &json!({"exclude_blocks": ["quote"]}),
    )]);
    let doc = lint(&e, "> Quoted leverage.\n\nOutside leverage.\n");
    assert_eq!(places(&doc), [("core:cat.dull".to_owned(), 3, 9)]);
}

#[test]
fn the_quote_context_covers_quoted_blocks() {
    let e = engine(&[tokens(
        "dull",
        "leverage",
        &json!({"contexts": {"skip": ["quote"]}}),
    )]);
    let doc = lint(&e, "> Quoted leverage.\n\nOutside leverage.\n");
    assert_eq!(places(&doc), [("core:cat.dull".to_owned(), 3, 9)]);
}

#[test]
fn list_and_quote_text_is_not_counted_as_paragraphs() {
    let e = engine(&[tokens("dull", "leverage", &json!({}))]);
    let doc = lint(&e, "One two.\n\n- item one\n\n> quote text\n\nLast.\n");
    assert_eq!(doc.paragraphs, 2);
    assert_eq!(doc.sentences, 4);
}

#[test]
fn an_allowlisted_phrase_still_holds_when_other_text_changes_length_in_lower_case() {
    // U+0130 lower-cases to three bytes, so byte offsets shift. The phrase must still hold.
    let e = engine(&[tokens(
        "dull",
        "leverage",
        &json!({"allowlist": ["financial leverage ratio"]}),
    )]);
    let doc = lint(
        &e,
        "\u{130}stanbul: the financial leverage ratio and a leverage point.\n",
    );
    assert_eq!(doc.findings.len(), 1);
    assert_eq!(doc.findings[0].matched_text(), "leverage");
    assert!(doc.findings[0].start().column() > 40);
}

#[test]
fn a_list_under_a_version_lead_in_carries_the_change_note_context() {
    let e = engine(&[tokens(
        "dull",
        "leverage",
        &json!({"contexts": {"skip": ["change-note"]}}),
    )]);
    let doc = lint(
        &e,
        "In 2.0:\n\n- Use leverage here.\n- More leverage.\n\nOutside leverage.\n",
    );
    assert_eq!(places(&doc), [("core:cat.dull".to_owned(), 6, 9)]);
    assert!(
        doc.contexts_seen
            .iter()
            .any(|t| t.as_str() == "change-note")
    );
}

#[test]
fn a_greek_final_sigma_does_not_defeat_an_allowlisted_phrase() {
    // Whole-string lower case turns the final sigma of "ΟΣ" into "ς" before a space.
    let e = engine(&[tokens(
        "dull",
        "leverage",
        &json!({"allowlist": ["ος leverage"]}),
    )]);
    let doc = lint(&e, "Ο ΟΣ leverage here and a leverage there.\n");
    assert_eq!(doc.findings.len(), 1);
    assert_eq!(doc.findings[0].start().column(), 26);
}

#[test]
fn a_plugin_rule_that_matches_one_byte_is_refused_when_the_plugin_loads() {
    // `\C\K\C` on "é" would give a span that starts inside the character. The pattern layer
    // refuses `\C`, so the plugin fails to load with the file and rule named, and no span can
    // reach the code that slices the document.
    let r = rule(
        "bytes",
        &json!({"kind": "pattern", "pattern": r"\C\K\C"}),
        &json!({}),
    );
    let (path, source) = common::category("cat", &[r]);
    let err = slopvac_rules::RuleSet::from_sources(
        &slopvac_model::PluginId::new("core").unwrap(),
        vec![(path, source)],
        &slopvac_rules::CompileOptions::default(),
    )
    .unwrap_err();
    let text = err.to_string();
    assert!(text.contains("not allowed"), "{text}");
    assert!(text.contains("cat.json"), "{text}");
}

#[test]
fn a_match_reset_reports_spans_that_are_safe_to_slice() {
    let e = engine(&[rule(
        "reset",
        &json!({"kind": "pattern", "pattern": r"caf\K."}),
        &json!({}),
    )]);
    let doc = lint(&e, "Order a café now.\n");
    assert_eq!(matched(&doc), ["é"]);
}

#[test]
fn a_match_reset_inside_a_lookahead_is_refused_when_the_plugin_loads() {
    // PCRE2 10.46 rejects `\K` in a lookaround, the only way to leave a start after the end.
    let r = rule(
        "odd",
        &json!({"kind": "pattern", "pattern": r"(?=é\K)"}),
        &json!({}),
    );
    let (path, source) = common::category("cat", &[r]);
    let err = slopvac_rules::RuleSet::from_sources(
        &slopvac_model::PluginId::new("core").unwrap(),
        vec![(path, source)],
        &slopvac_rules::CompileOptions::default(),
    )
    .unwrap_err();
    assert!(err.to_string().contains("lookarounds"), "{err}");
}

#[test]
fn a_rule_reads_the_prose_of_a_raw_html_block_at_its_exact_position() {
    let e = engine(&[tokens("dull", "leverage", &json!({}))]);
    let doc = lint(
        &e,
        "Intro.\n\n<table>\n<tr>\n<td>We leverage data</td>\n</tr>\n</table>\n",
    );
    assert_eq!(places(&doc), [("core:cat.dull".to_owned(), 5, 8)]);
}

#[test]
fn a_raw_html_block_counts_in_words_sentences_and_paragraphs() {
    let e = engine(&[tokens("dull", "leverage", &json!({}))]);
    let doc = lint(&e, "One two.\n\n<p>Three four five.</p>\n");
    // 2 + 3 words, a sentence in each block, and one paragraph for each block.
    assert_eq!((doc.words, doc.sentences, doc.paragraphs), (5, 2, 2));
}

#[test]
fn a_table_cell_with_two_sentences_counts_as_two_sentences() {
    let e = engine(&[tokens("dull", "leverage", &json!({}))]);
    let doc = lint(&e, "|A|B|\n|-|-|\n|Stop it. Then wait.|Done.|\n");
    // A, B, "Stop it.", "Then wait." and "Done.". Words: 1 + 1 + 2 + 2 + 1.
    assert_eq!((doc.words, doc.sentences), (7, 5));
}

#[rstest]
#[case::plain_lf("Stop it. Then wait.", "\n", 18, 27, 11)]
#[case::plain_crlf("Stop it. Then wait.", "\r\n", 20, 29, 11)]
#[case::inline_code_lf("Stop `x`. Then wait.", "\n", 19, 28, 12)]
#[case::inline_code_crlf("Stop `x`. Then wait.", "\r\n", 21, 30, 12)]
fn a_sentence_rule_matches_the_second_sentence_of_a_table_cell_at_its_exact_position(
    #[case] cell: &str,
    #[case] eol: &str,
    #[case] start: usize,
    #[case] end: usize,
    #[case] column: usize,
) {
    // A cell is split into sentences, so a sentence-scoped pattern does not span its full
    // stop, and an anchored one finds the second sentence where it starts in the cell.
    let e = engine(&[
        rule(
            "across",
            &json!({"kind": "pattern", "pattern": r"Stop.*\. Then"}),
            &json!({"scope": "sentence"}),
        ),
        rule(
            "second",
            &json!({"kind": "pattern", "pattern": r"^Then wait"}),
            &json!({"scope": "sentence"}),
        ),
    ]);
    let source = format!("|H|{eol}|-|{eol}|{cell}|{eol}");
    let doc = lint(&e, &source);
    assert_eq!(doc.findings.len(), 1, "{:?}", doc.findings);
    let f = &doc.findings[0];
    assert_eq!(*f.rule_id(), id("core:cat.second"));
    let span = f.extent().unwrap().span;
    assert_eq!((span.start(), span.end()), (start, end));
    assert_eq!((f.start().line(), f.start().column()), (3, column));
    assert_eq!(f.matched_text(), &source[start..end]);
}

#[rstest]
#[case::mdx("a.mdx", "|H|\n|-|\n|Stop it. Then wait.|\n", 3)]
fn a_sentence_rule_matches_a_later_sentence_of_an_mdx_cell_at_its_exact_position(
    #[case] path: &str,
    #[case] source: &str,
    #[case] line: usize,
) {
    let e = engine(&[rule(
        "second",
        &json!({"kind": "pattern", "pattern": r"^Then wait"}),
        &json!({"scope": "sentence"}),
    )]);
    let doc = e.lint(&Input::mdx(path, source)).unwrap();
    assert_eq!(doc.findings.len(), 1, "{:?}", doc.findings);
    let f = &doc.findings[0];
    let at = source.find("Then wait").unwrap();
    let span = f.extent().unwrap().span;
    assert_eq!((span.start(), span.end()), (at, at + "Then wait".len()));
    assert_eq!(f.start().line(), line);
    assert_eq!(f.matched_text(), "Then wait");
}

/// Each cell of a standalone HTML table is a sentence unit, as a Markdown or MDX cell is
/// (bead slopvac-8l4.24.68): a sentence never runs across adjacent cells on one line, whatever
/// the cells hold and however deep the table sits.
#[rstest]
#[case::text_cells("<table><tr><td>No period</td><td>Next one.</td></tr></table>\n")]
#[case::heading_cells(
    "<table><tr><td><h2>No period</h2></td><td><h2>Next one.</h2></td></tr></table>\n"
)]
// The inner cell is row 0, column 0, as the outer one is.
#[case::nested_cell(
    "<table><tr><td>No period<table><tr><td>Next one.</td></tr></table></td></tr></table>\n"
)]
#[case::nested_cells_side_by_side(
    "<table><tr><td><table><tr><td>No period</td></tr></table></td>\
     <td><table><tr><td>Next one.</td></tr></table></td></tr></table>\n"
)]
fn standalone_html_cells_on_one_line_are_separate_sentences(#[case] source: &str) {
    let e = engine(&[rule(
        "second",
        &json!({"kind": "pattern", "pattern": r"^Next one"}),
        &json!({"scope": "sentence"}),
    )]);
    let doc = e.lint(&Input::html("a.html", source)).unwrap();
    let at = source.find("Next one").unwrap();
    let found: Vec<_> = doc
        .findings
        .iter()
        .filter_map(|f| f.extent().map(|x| (x.span.start(), x.span.end())))
        .collect();
    assert_eq!(found, [(at, at + "Next one".len())]);
}

#[test]
fn a_raw_html_block_with_several_elements_is_one_paragraph() {
    let e = engine(&[tokens("dull", "leverage", &json!({}))]);
    let doc = lint(
        &e,
        "<table>\n<tr><td>One two.</td><td>Three.</td></tr>\n</table>\n",
    );
    assert_eq!((doc.words, doc.sentences, doc.paragraphs), (3, 2, 1));
}

#[test]
fn a_raw_html_block_in_a_quote_is_a_plain_paragraph_as_in_2x() {
    // 2.x records the prose of a raw HTML block as a paragraph whatever holds it, so a quote
    // exclusion or context does not reach it.
    let e = engine(&[tokens(
        "dull",
        "leverage",
        &json!({"contexts": {"skip": ["quote"]}, "exclude_blocks": ["quote"]}),
    )]);
    let doc = lint(
        &e,
        "> <td>Quoted leverage</td>\n\n<td>Outside leverage</td>\n",
    );
    assert_eq!(
        places(&doc),
        [
            ("core:cat.dull".to_owned(), 1, 14),
            ("core:cat.dull".to_owned(), 3, 13)
        ]
    );
}

#[test]
fn raw_html_headings_and_list_items_are_paragraphs_for_exclude_blocks_as_in_2x() {
    let e = engine(&[tokens(
        "dull",
        "leverage",
        &json!({"exclude_blocks": ["heading", "list-item", "table"]}),
    )]);
    let doc = lint(
        &e,
        "<h1>On leverage</h1>\n\n<ul><li>Some leverage.</li></ul>\n\n- item\n\n  <p>Inner leverage.</p>\n",
    );
    assert_eq!(
        places(&doc),
        [
            ("core:cat.dull".to_owned(), 1, 8),
            ("core:cat.dull".to_owned(), 3, 14),
            ("core:cat.dull".to_owned(), 7, 12)
        ]
    );
}

#[test]
fn a_cell_without_a_final_period_runs_into_the_next_cell_as_in_2x() {
    let e = engine(&[tokens("dull", "leverage", &json!({}))]);
    let doc = lint(
        &e,
        "<table>\n<tr><td>No period</td><td>Next one.</td></tr>\n</table>\n",
    );
    // The Python reference reads 4 words in 1 sentence and 1 paragraph.
    assert_eq!((doc.words, doc.sentences, doc.paragraphs), (4, 1, 1));
}

#[test]
fn a_markdown_fence_inside_a_raw_html_block_is_code_not_prose() {
    let e = engine(&[tokens("dull", "leverage", &json!({}))]);
    let doc = lint(
        &e,
        "<div>\n```\nleverage code\n```\nSee leverage now.\n</div>\n",
    );
    // Only the line after the fence is prose: 3 words, one sentence.
    assert_eq!(places(&doc), [("core:cat.dull".to_owned(), 5, 5)]);
    assert_eq!((doc.words, doc.sentences, doc.paragraphs), (3, 1, 1));
}

#[test]
fn an_unclosed_fence_inside_a_raw_html_block_runs_to_its_end() {
    let e = engine(&[tokens("dull", "leverage", &json!({}))]);
    let doc = lint(&e, "<div>\nSee leverage.\n~~~\nleverage code\n</div>\n");
    assert_eq!(places(&doc), [("core:cat.dull".to_owned(), 2, 5)]);
}

/// Two cells whose text makes one sentence in 2.x: "Fast and slow".
const SPLIT_SENTENCE: &str = "<table>\n<tr><td>Fast and</td><td>slow</td></tr>\n</table>\n";

#[test]
fn a_sentence_match_across_html_elements_maps_to_the_source_extent() {
    for scope in ["sentence", "body-sentence"] {
        let e = engine(&[rule(
            "pair",
            &json!({"kind": "pattern", "pattern": r"^Fast\b.*slow$"}),
            &json!({"scope": scope}),
        )]);
        let doc = lint(&e, SPLIT_SENTENCE);
        assert_eq!(doc.findings.len(), 1, "{scope}");
        let span = doc.findings[0].extent().unwrap().span;
        // "Fast" starts at byte 16 and "slow" ends at byte 37.
        assert_eq!((span.start(), span.end()), (16, 37), "{scope}");
    }
}

#[test]
fn a_tab_indented_fence_inside_a_raw_html_block_is_code() {
    let e = engine(&[tokens("dull", "leverage", &json!({}))]);
    let doc = lint(
        &e,
        "<div>\n\t```\nleverage code\n\t```\nSee leverage now.\n</div>\n",
    );
    assert_eq!(places(&doc), [("core:cat.dull".to_owned(), 5, 5)]);
    assert_eq!((doc.words, doc.sentences), (3, 1));
}

#[test]
fn a_fence_in_a_raw_html_block_is_code_with_every_line_ending() {
    let e = engine(&[tokens("dull", "leverage", &json!({}))]);
    for eol in ["\n", "\r\n", "\r"] {
        let text = [
            "<div>",
            "```",
            "leverage code",
            "```",
            "See leverage now.",
            "</div>",
            "",
        ]
        .join(eol);
        let doc = lint(&e, &text);
        assert_eq!(
            places(&doc),
            [("core:cat.dull".to_owned(), 5, 5)],
            "{eol:?}"
        );
        assert_eq!((doc.words, doc.sentences), (3, 1), "{eol:?}");
    }
}

/// The repro of slopvac-8l4.3.87: a table of measured results, then a paragraph.
const LATENCY_TABLE: &str = "# Parser notes\n\n\
| Experiment | Result | Decision |\n\
|---|---|---|\n\
| Config spike | Both resolve 10,000 files in under 9 µs. | Keep the layer stack. |\n\
| Size check | The index file is 4 MiB and 120 lines. | Cap it. |\n\
| Parser spike | The parser reads one file in 4 ms. | Keep it. |\n\
\n\
The loader resolves each file in under 9 µs.\n";

#[test]
fn a_paragraph_rule_skips_table_cells() {
    let e = engine(&[tokens("dull", "leverage", &json!({"scope": "paragraph"}))]);
    let doc = lint(
        &e,
        "| Tool | Use |\n|---|---|\n| a | We leverage it. |\n\nWe leverage it.\n",
    );
    assert_eq!(places(&doc), [("core:cat.dull".to_owned(), 5, 4)]);
}

#[test]
fn implementation_leak_is_silent_in_table_rows_and_reports_the_paragraph() {
    let doc = common::legacy_engine("normal")
        .lint(&Input::markdown("docs/design/spec.md", LATENCY_TABLE))
        .unwrap();
    let leaks: Vec<(usize, usize)> = doc
        .findings
        .iter()
        .filter(|f| *f.rule_id() == id("core:prose-scope.implementation-leak"))
        .map(|f| (f.start().line(), f.start().column()))
        .collect();
    assert_eq!(leaks, [(9, 40)]);
}

#[rstest]
#[case::with_a_why(json!({"why": "The word hides the action."}), Some("The word hides the action."))]
#[case::without_one(json!({}), None)]
fn a_finding_carries_its_rules_why(#[case] extra: serde_json::Value, #[case] why: Option<&str>) {
    let e = engine(&[tokens("dull", "leverage", &extra)]);
    let doc = lint(&e, "Please leverage the tool.\n");
    let found: Vec<_> = doc
        .findings
        .iter()
        .map(|f| f.why().map(slopvac_model::NonEmptyString::as_str))
        .collect();
    assert_eq!(found, [why]);
}

/// An extracted file's finding is rebuilt at its place in the file, and keeps the `why`.
#[rstest]
#[case::with_a_why(json!({"why": "The word hides the action."}), Some("The word hides the action."))]
#[case::without_one(json!({}), None)]
fn an_extracted_finding_carries_its_rules_why(
    #[case] extra: serde_json::Value,
    #[case] why: Option<&str>,
) {
    let e = engine(&[tokens("dull", "leverage", &extra)]);
    let source = "== Title\nPlease leverage the tool.\n";
    let input = slopvac_engine::ExtractedInput::new("doc.adoc", source, "acme:asciidoc");
    let segment = slopvac_engine::ExtractedSegment {
        span: 9..source.len(),
        context: "prose".to_owned(),
        text: None,
    };
    let doc = e.lint_extracted(&input, Ok(vec![segment])).unwrap().0;
    let found: Vec<_> = doc
        .findings
        .iter()
        .map(|f| {
            (
                f.start().line(),
                f.why().map(slopvac_model::NonEmptyString::as_str),
            )
        })
        .collect();
    assert_eq!(found, [(2, why)]);
}

/// The source span of each finding of `rule`, as `(start, end)`.
fn spans_of(doc: &slopvac_model::Document, rule: &str) -> Vec<(usize, usize)> {
    doc.findings
        .iter()
        .filter(|f| f.rule_id().as_str() == rule)
        .map(|f| {
            let span = f.extent().unwrap().span;
            (span.start(), span.end())
        })
        .collect()
}

/// A paragraph with a comment between two spaces. `One.` is 0..4, the comment 5..20, the
/// space after it 20 and `Next` 21..25.
const SPACED_COMMENT: &str = "One. <!-- a note --> Next sentence.\n";

/// slopvac-8l4.6.23: the space after a comment stays in the prose, so a match on it reads
/// the source byte it read before the double space went, and a match before the comment
/// keeps its place.
#[test]
fn a_comment_between_two_spaces_keeps_the_span_of_the_space_after_it() {
    let e = engine(&[
        rule(
            "space",
            &json!({"kind": "pattern", "pattern": " (?=Next)"}),
            &json!({}),
        ),
        tokens("one", "One", &json!({})),
        tokens("next", "Next", &json!({})),
    ]);
    let doc = lint(&e, SPACED_COMMENT);
    assert_eq!(spans_of(&doc, "core:cat.space"), [(20, 21)]);
    assert_eq!(spans_of(&doc, "core:cat.one"), [(0, 3)]);
    assert_eq!(spans_of(&doc, "core:cat.next"), [(21, 25)]);
}

/// The cost of keeping the space after the comment: a match that ends on the space before
/// it now ends on the space after it, so its span covers the comment.
#[test]
fn a_match_on_the_space_before_a_comment_spans_the_comment() {
    let e = engine(&[rule(
        "stop",
        &json!({"kind": "pattern", "pattern": r"\. "}),
        &json!({}),
    )]);
    assert_eq!(
        spans_of(&lint(&e, SPACED_COMMENT), "core:cat.stop"),
        [(3, 21)]
    );
}

/// The core spacing rule sees one space where the source has one on each side of a
/// comment, and still sees two the author typed.
#[rstest]
#[case::spaced_comment(SPACED_COMMENT, &[])]
#[case::double_space("One.  Next sentence.\n", &[(2, 7)])]
fn the_spacing_rule_reads_a_comment_between_two_spaces_as_one(
    #[case] source: &str,
    #[case] expected: &[(usize, usize)],
) {
    let doc = lint(&common::legacy_engine("strict"), source);
    assert_eq!(spans_of(&doc, "core:prose-craft.spacing"), expected);
}

/// `max_unicode_dashes` counts the dashes in an extracted file, not the findings of the dash
/// rule: no rule is loaded here, so there are no findings and the count is all that gates. Line
/// 2 holds one dash and line 3 two. A count at the limit passes, and a changed-line scope counts
/// only the dashes on its lines, as the text path does.
#[rstest]
#[case::over_the_limit(1, None, &["3 Unicode dash(es), limit 1"])]
#[case::at_the_limit(3, None, &[])]
#[case::changed_line_within_the_limit(1, Some(2..=2), &[])]
#[case::changed_line_over_the_limit(1, Some(3..=3), &["2 Unicode dash(es), limit 1"])]
fn an_extracted_file_counts_its_dashes_against_the_ceiling(
    #[case] limit: usize,
    #[case] changed: Option<std::ops::RangeInclusive<u32>>,
    #[case] reasons: &[&str],
) {
    let mut settings = crate::common::settings();
    settings.thresholds.max_unicode_dashes = Some(limit);
    let e = slopvac_engine::Engine::new(Vec::new(), settings).unwrap();
    let source = "== Title\nOne \u{2014} two.\nThree \u{2014} four \u{2013} five.\n";
    let lines: Option<Vec<_>> = changed.map(|r| vec![r]);
    let input = slopvac_engine::ExtractedInput::new("doc.adoc", source, "acme:asciidoc")
        .with_changed_lines(lines.as_deref());
    let segment = slopvac_engine::ExtractedSegment {
        span: 9..source.len(),
        context: "prose".to_owned(),
        text: None,
    };
    let doc = e.lint_extracted(&input, Ok(vec![segment])).unwrap().0;
    assert!(doc.findings.is_empty());
    assert_eq!(doc.gate.reasons(), reasons);
}
