//! Metric rules: a counted measurement compared with a threshold.
//!
//! Expected counts are worked out by hand from the metric definitions in the 2.x reference.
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
#![allow(clippy::assert_is_empty, clippy::cloned_ref_to_slice_refs)]

use crate::common;

use common::{engine, rule};
use rstest::rstest;
use serde_json::{Value, json};
use slopvac_model::{Document, Severity};

/// A metric rule `cat.m` that says what it measured and the limit.
fn metric(name: &str, threshold: f64, comparison: &str, extra: &Value) -> Value {
    let mut extra = extra.clone();
    extra["message"] = json!("Got {match} over {replacement}.");
    rule(
        "m",
        &json!({"kind": "metric", "metric": name, "threshold": threshold, "comparison": comparison}),
        &extra,
    )
}

fn lint(rule: &Value, text: &str) -> Document {
    engine(&[rule.clone()])
        .lint(&slopvac_engine::Input::markdown("a.md", text))
        .unwrap()
}

/// `(line, message)` of each finding.
fn hits(doc: &Document) -> Vec<(usize, String)> {
    doc.findings
        .iter()
        .map(|f| (f.start().line(), f.message().as_str().to_owned()))
        .collect()
}

fn gt(name: &str, threshold: f64) -> Value {
    metric(name, threshold, "gt", &json!({"scope": "sentence"}))
}

#[test]
fn a_sentence_over_the_word_limit_is_reported_with_the_span_of_the_sentence() {
    let doc = lint(
        &gt("sentence_words", 5.0),
        "Short one.\nThis second sentence has six words.\n",
    );
    assert_eq!(hits(&doc), [(2, "Got 6 over 5.".to_owned())]);
    let f = &doc.findings[0];
    let sentence = "This second sentence has six words.";
    let span = f.extent().expect("a sentence hit has a span").span;
    assert_eq!(
        (
            f.start().column(),
            span.start(),
            span.end(),
            f.matched_text()
        ),
        (1, 11, 11 + sentence.len(), sentence)
    );
    assert_eq!(f.severity(), Severity::Warning);
    assert_eq!(doc.warnings, 1);
}

#[test]
fn a_noun_stack_finding_reports_the_range_of_the_stack() {
    let doc = lint(
        &gt("multiword_noun_words", 2.0),
        "We read the container orchestration platform migration strategy.\n",
    );
    let f = &doc.findings[0];
    let span = f.extent().expect("a noun stack has a range").span;
    assert_eq!(
        (span.start(), span.end(), f.matched_text()),
        (
            12,
            63,
            "container orchestration platform migration strategy"
        )
    );
}

#[test]
fn a_word_limit_with_a_text_type_skips_sentences_of_another_type() {
    let rule = metric(
        "sentence_words",
        3.0,
        "gt",
        &json!({"scope": "sentence", "text_type": "procedural"}),
    );
    let doc = lint(
        &rule,
        "Open the valve and close the door.\n\nThe valve controls the flow of water.\n",
    );
    assert_eq!(hits(&doc), [(1, "Got 7 over 3.".to_owned())]);
}

#[test]
fn clause_boundaries_are_shown_as_clauses() {
    // Two semicolons are two boundaries, shown as 3 clauses against a limit of 1 + 1.
    let doc = lint(
        &gt("clause_boundaries", 1.0),
        "We read it; we parse it; we emit it.\n",
    );
    assert_eq!(hits(&doc), [(1, "Got 3 over 2.".to_owned())]);
}

#[test]
fn a_lead_in_counts_the_words_before_the_colon_and_needs_a_colon() {
    let text = "Check the oil level in the tank and then the water level in the radiator: both low.\n\n\
                Check the oil level in the tank and then the water level in the radiator today.\n";
    let doc = lint(&gt("lead_in_words", 10.0), text);
    assert_eq!(hits(&doc), [(1, "Got 15 over 10.".to_owned())]);
}

#[test]
fn a_noun_stack_is_measured_in_words() {
    let doc = lint(
        &gt("multiword_noun_words", 3.0),
        "The container orchestration platform migration strategy is slow.\n",
    );
    assert_eq!(hits(&doc), [(1, "Got 5 over 3.".to_owned())]);
}

#[test]
fn a_series_is_measured_in_items() {
    let doc = lint(&gt("coordinated_items", 3.0), "We ship a, b, c, and d.\n");
    assert_eq!(hits(&doc), [(1, "Got 4 over 3.".to_owned())]);
}

/// An item after the first that opens with its own subject and finite verb is a clause and
/// is left out of the count; a clause inside an item leaves the item in.
#[rstest]
#[case::a_relative_clause_inside_a_middle_item(
    "We ship the parser, a loader that it invokes, the cache, and the report.\n",
    "Got 4 over 2."
)]
#[case::a_last_item_with_a_modified_subject(
    "We ship a parser, a loader, a cache, and the new worker stopped.\n",
    "Got 3 over 2."
)]
fn a_series_leaves_out_an_item_that_opens_a_clause(#[case] text: &str, #[case] message: &str) {
    let doc = lint(&gt("coordinated_items", 2.0), text);
    assert_eq!(hits(&doc), [(1, message.to_owned())]);
}

#[test]
fn a_paragraph_counts_its_sentences_but_a_list_item_does_not() {
    let rule = metric(
        "paragraph_sentences",
        2.0,
        "gt",
        &json!({"scope": "paragraph"}),
    );
    let doc = lint(
        &rule,
        "One. Two. Three.\n\n- One. Two. Three.\n\n> One. Two. Three.\n",
    );
    assert_eq!(hits(&doc), [(1, "Got 3 over 2.".to_owned())]);
}

#[test]
fn a_raw_html_block_is_one_paragraph_for_the_paragraph_metrics() {
    let rule = metric(
        "paragraph_sentences",
        2.0,
        "gt",
        &json!({"scope": "paragraph"}),
    );
    // Two cells of two sentences each: four sentences in the one block, as in 2.x.
    let doc = lint(
        &rule,
        "<table>\n<tr><td>One. Two.</td><td>Three. Four.</td></tr>\n</table>\n",
    );
    assert_eq!(hits(&doc), [(2, "Got 4 over 2.".to_owned())]);
}

/// A one-cell table with `cell` as its body row, written with the line ending `eol`.
fn one_cell_table(cell: &str, eol: &str) -> String {
    format!("|H|{eol}|-|{eol}|{cell}|{eol}")
}

#[rstest]
#[case::plain_lf("Stop it. Wait now.", "\n")]
#[case::plain_crlf("Stop it. Wait now.", "\r\n")]
#[case::inline_code_lf("Stop `x`. Wait now.", "\n")]
#[case::inline_code_crlf("Stop `x`. Wait now.", "\r\n")]
fn a_table_cell_is_split_into_sentences_for_a_sentence_metric(
    #[case] cell: &str,
    #[case] eol: &str,
) {
    // The cell is two sentences of two words, not one sentence of four.
    let rule = gt("sentence_words", 1.0);
    let doc = lint(&rule, &one_cell_table(cell, eol));
    assert_eq!(
        hits(&doc),
        [
            (3, "Got 2 over 1.".to_owned()),
            (3, "Got 2 over 1.".to_owned())
        ]
    );
}

#[rstest]
#[case::plain_lf("The valve opens. Close the door now.", "\n")]
#[case::plain_crlf("The valve opens. Close the door now.", "\r\n")]
#[case::inline_code_lf("The `valve` opens. Close the door now.", "\n")]
#[case::inline_code_crlf("The `valve` opens. Close the door now.", "\r\n")]
fn each_sentence_of_a_table_cell_has_its_own_text_type(#[case] cell: &str, #[case] eol: &str) {
    // The cell opens with a descriptive sentence, but its second sentence is an instruction,
    // so a procedural limit reads only the second: four words.
    let rule = metric(
        "sentence_words",
        1.0,
        "gt",
        &json!({"scope": "sentence", "text_type": "procedural"}),
    );
    let doc = lint(&rule, &one_cell_table(cell, eol));
    assert_eq!(hits(&doc), [(3, "Got 4 over 1.".to_owned())]);
}

#[test]
fn a_sentence_metric_reads_a_raw_html_block_as_one_text() {
    let rule = gt("sentence_words", 3.0);
    // "No period Next one." is one sentence of four words in 2.x, not two cells of two.
    let doc = lint(
        &rule,
        "<table>\n<tr><td>No period</td><td>Next one.</td></tr>\n</table>\n",
    );
    assert_eq!(hits(&doc), [(2, "Got 4 over 3.".to_owned())]);
}

#[test]
fn a_long_paragraph_counts_only_when_three_sentences_hold_a_series() {
    let rule = metric(
        "enumerating_paragraph_words",
        10.0,
        "gt",
        &json!({"scope": "paragraph"}),
    );
    let three = "We buy a, b, and c. We sell d, e, and f. We keep g, h, and i.";
    let two = "We buy a, b, and c. We sell d, e, and f. We keep g and h today.";
    let doc = lint(&rule, &format!("{three}\n\n{two}\n"));
    // Each series sentence is six words; the paragraph is 18.
    assert_eq!(hits(&doc), [(1, "Got 18 over 10.".to_owned())]);
}

/// A paragraph of exactly 10 common nouns and no adjective: the fewest nouns over which
/// `adjectives_per_noun` gives a ratio.
const TEN_NOUNS: &str = "The cat sat on the mat by the door of the house near the road to the town \
    with the church, the tower, the bell and the clock.";

/// `text` with [`TEN_NOUNS`] after it.
fn with_nouns(text: &str) -> String {
    format!("{text}\n{TEN_NOUNS}\n")
}

#[test]
fn a_document_metric_reports_on_the_first_line() {
    let doc = lint(
        &adjectives_rule(),
        &with_nouns("# Title\n\nA beautiful careless migration.\n"),
    );
    // `beautiful` and `careless` are adjectives; `migration` and the 10 are the nouns.
    assert_eq!(hits(&doc), [(1, "Got 0.18 over 0.01.".to_owned())]);
}

#[test]
fn fewer_than_ten_nouns_give_no_ratio() {
    // One adjective and one noun would be 1.00.
    assert_eq!(hits(&lint(&adjectives_rule(), "Plain words here.\n")), []);
    let nine = "The cat sat on the mat by the door of the house near the road to the town \
                with the church, the tower and the old clock.\n";
    assert_eq!(hits(&lint(&adjectives_rule(), nine)), []);
    let ten = nine.replace("the tower", "the tower, the bell");
    assert_eq!(
        hits(&lint(&adjectives_rule(), &ten)),
        [(1, "Got 0.10 over 0.01.".to_owned())]
    );
}

/// Labels are left out of the adjective count: a heading, a table cell and the bold label
/// that opens a paragraph or a list item. Running prose counts every adjective, a repeated one
/// each time. Each case gives the adjectives and the nouns its text adds to the 10.
#[rstest]
#[case::repeated_in_prose(
    "Beautiful migration. Beautiful validation. Beautiful connection.\n",
    (3, 3)
)]
#[case::repeated_in_items(
    "- Beautiful migration.\n- Beautiful validation.\n- Beautiful connection.\n",
    (3, 3)
)]
#[case::prose_after_an_item_label("- **Note:** a beautiful migration.\n", (1, 1))]
#[case::prose_after_a_colon_outside_the_label("- **Note**: a beautiful migration.\n", (1, 1))]
#[case::prose_after_a_colon_inside_the_label(
    "**Build: careful:** a beautiful migration.\n",
    (1, 1)
)]
#[case::prose_after_a_paragraph_label(
    "**Expect:** beautiful migration, careful validation.\n",
    (2, 2)
)]
#[case::prose_under_a_heading("# Beautiful\n\nA careful migration.\n", (1, 1))]
#[case::prose_after_a_table("| Beautiful |\n|---|\n| x |\n\nA careful migration.\n", (1, 1))]
#[case::bold_with_no_colon("- **Beautiful** migration.\n", (1, 1))]
#[case::bold_phrase_in_a_sentence("**Beautiful migration** is careful.\n", (2, 1))]
#[case::colon_with_no_bold("- The migration is beautiful: careful.\n", (2, 1))]
#[case::label_in_mid_sentence("The migration is **Careful:** beautiful.\n", (2, 1))]
#[case::mismatched_label_delimiters(
    "**Beautiful migration, beautiful validation, beautiful connection:__ The migration runs.\n",
    (3, 4)
)]
fn decoration_in_running_prose_is_counted(#[case] text: &str, #[case] counts: (u32, u32)) {
    let doc = lint(&adjectives_rule(), &with_nouns(text));
    let value = f64::from(counts.0) / f64::from(counts.1 + 10);
    assert_eq!(hits(&doc), [(1, format!("Got {value:.2} over 0.01."))]);
}

#[rstest]
#[case::one_label_on_every_item(
    "- **Expect (negative):** the migration leaves no residue.\n- **Expect (negative):** the connection keeps no session.\n- **Expect (negative):** the validation emits no message.\n"
)]
#[case::distinct_item_labels(
    "- **Beautiful:** the migration.\n- **Careful:** the validation.\n- **Powerful:** the connection.\n"
)]
#[case::headings("# Beautiful migration\n\n## Careful validation\n\nThe migration runs.\n")]
#[case::table_cells(
    "| Beautiful | Careful |\n|---|---|\n| migration | validation |\n\nThe migration runs.\n"
)]
#[case::paragraph_label("**Beautiful:** the migration runs.\n")]
#[case::numbered_labels("1. **Careful:** the migration.\n2. **Powerful:** the validation.\n")]
#[case::colon_after_the_bold("- **Beautiful**: the migration.\n")]
#[case::underscore_label("- __Beautiful:__ the migration.\n")]
#[case::colon_inside_the_label(
    "**Build: Beautiful migration, beautiful validation, beautiful connection:** The migration runs.\n"
)]
#[case::emphasis_nested_in_the_label(
    "**Build: _Beautiful_ migration, beautiful validation, beautiful connection:** The migration runs.\n"
)]
#[case::plain_nouns("The migration and the validation.\n")]
#[case::every_label_kind(
    "# Careful\n\n| Powerful |\n|---|\n| x |\n\n- **Beautiful:** the migration.\n"
)]
fn a_label_is_not_a_modified_noun(#[case] text: &str) {
    assert_eq!(hits(&lint(&adjectives_rule(), &with_nouns(text))), []);
}

fn adjectives_rule() -> Value {
    metric(
        "adjectives_per_noun",
        0.01,
        "gt",
        &json!({"scope": "document"}),
    )
}

#[test]
fn a_bold_key_that_opens_a_table_cell_is_not_emphasis() {
    let rule = metric(
        "bold_spans_per_1000_words",
        5.0,
        "gt",
        &json!({"scope": "document"}),
    );
    let doc = lint(
        &rule,
        "| **One.** | word word |\n|---|---|\n| **Two.** | word |\n",
    );
    assert_eq!(hits(&doc), []);
    // A pipe in prose opens no cell: one span over five words.
    let doc = lint(&rule, "Use | **fast** for this mode.\n");
    assert_eq!(hits(&doc), [(1, "Got 200.00 over 5.00.".to_owned())]);
}

#[test]
fn dashes_are_counted_per_thousand_prose_words() {
    // Two dashes over four words: 500 per thousand.
    let doc = lint(
        &metric(
            "dash_per_1000_words",
            5.0,
            "gt",
            &json!({"scope": "document"}),
        ),
        "A — b. C — d.\n",
    );
    assert_eq!(hits(&doc), [(1, "Got 500.00 over 5.00.".to_owned())]);
}

/// A `pattern_per_1000_words` rule over `pattern`, with a message that shows `{lines}`.
fn counted(pattern: &str, threshold: f64, more: &Value) -> Value {
    let mut matcher = json!({"kind": "metric", "metric": "pattern_per_1000_words",
        "threshold": threshold, "pattern": pattern});
    for (k, v) in more.as_object().into_iter().flatten() {
        matcher[k] = v.clone();
    }
    rule(
        "m",
        &matcher,
        &json!({"scope": "document", "message": "Got {match} over {replacement} on {lines}."}),
    )
}

#[test]
fn a_pattern_metric_counts_its_matches_per_thousand_prose_words_and_lists_their_lines() {
    // Two matches over six prose words, on lines 1 and 7: the fenced and the inline code are
    // no prose, so neither their matches nor their words count.
    let text = "Every word here.\n\n```\nevery every\n```\n\nAnd `every` every one.\n";
    let doc = lint(&counted("(?i)\\bevery\\b", 5.0, &json!({})), text);
    assert_eq!(
        hits(&doc),
        [(1, "Got 333.33 over 5.00 on 1, 7.".to_owned())]
    );
    assert!(
        doc.findings[0].extent().is_none(),
        "a page finding has no range"
    );
}

#[test]
fn a_pattern_metric_without_its_case_flag_matches_the_case_it_names() {
    let doc = lint(
        &counted("\\bevery\\b", 5.0, &json!({})),
        "Every word here.\n",
    );
    assert_eq!(hits(&doc), []);
}

/// A `good` example may hold a match and stay under the threshold, so the loader leaves a
/// metric's examples to the case runner, which measures them as lint does.
#[test]
fn a_pattern_metric_example_is_judged_by_its_measure_not_by_a_match() {
    let mut rule = counted("\\bmark\\b", 300.0, &json!({"comparison": "gt"}));
    rule["examples"] = json!([{"bad": "mark.", "good": "mark appears only once in these words."}]);
    let engine = engine(&[rule]);
    let count = |text: &str| {
        engine
            .lint(&slopvac_engine::Input::markdown("a.md", text))
            .unwrap()
            .findings
            .len()
    };
    assert_eq!(count("mark."), 1);
    assert_eq!(count("mark appears only once in these words."), 0);
    let report = slopvac_engine::cases::run_cases(&engine, None).unwrap();
    assert!(report.is_clean(), "{report}");
}

/// The masked subject keeps the line terminator that ends the file, so a pattern sees it.
#[test]
fn a_pattern_metric_sees_the_line_terminator_that_ends_the_file() {
    let doc = lint(&counted("\\n", 1.0, &json!({})), "word\n");
    assert_eq!(hits(&doc), [(1, "Got 1000.00 over 1.00 on 1.".to_owned())]);
    let doc = lint(&counted("word\\z", 1.0, &json!({})), "word\n");
    assert_eq!(hits(&doc), []);
}

/// The shipped `core:ai-tells-formatting.em-dash-density` rule, as the core plugin ships it.
fn shipped_dash_rule() -> Value {
    let category = common::read_json(
        &common::root()
            .join("crates/slopvac-plugin-loader/core/categories/ai-tells-formatting.json"),
    );
    category["rules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == "em-dash-density")
        .expect("the shipped rule")
        .clone()
}

#[test]
fn the_shipped_dash_rule_counts_its_pattern() {
    assert_eq!(
        shipped_dash_rule()["match"]["metric"],
        "pattern_per_1000_words"
    );
}

/// The shipped rule measures what the legacy `dash_per_1000_words` metric measures, which stays
/// the independent oracle: the same value on prose, tables, arrows and code.
#[test]
fn the_shipped_dash_rule_measures_what_the_dash_metric_measures() {
    let text = "A — b -- c. The x--y and <-- arrow stay.\n\n| — | -- |\n|---|---|\n\n`a -- b` d.\n";
    let dash = lint(
        &metric(
            "dash_per_1000_words",
            1.0,
            "gt",
            &json!({"scope": "document"}),
        ),
        text,
    );
    let mut shipped = shipped_dash_rule();
    shipped["match"]["threshold"] = json!(1.0);
    shipped["message"] = json!("Got {match} over {replacement}.");
    let shipped = lint(&shipped, text);
    assert_eq!(dash.findings.len(), 1);
    assert_eq!(hits(&shipped), hits(&dash));
}

/// Masking turns each byte of inline code into a space, so a pattern that matches a space can
/// match inside a character of the source, here inside `é`. The finding still reports its line.
#[test]
fn a_match_inside_a_masked_character_reports_its_line() {
    let doc = lint(&counted("[ ]", 1.0, &json!({})), "A `é` word.\n");
    let hits = hits(&doc);
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0].0, 1);
    assert!(hits[0].1.ends_with(" on 1."), "{hits:?}");
}

/// `{lines}` names the first 20 lines that hold a match and counts the rest.
#[test]
fn the_lines_of_the_matches_stop_at_twenty_and_count_the_rest() {
    let text = "every word here.\n".repeat(25);
    let doc = lint(&counted("every", 5.0, &json!({})), &text);
    let first: Vec<String> = (1..=20).map(|n| n.to_string()).collect();
    assert_eq!(
        hits(&doc),
        [(
            1,
            format!("Got 333.33 over 5.00 on {}, +5 more.", first.join(", "))
        )]
    );
}

#[rstest]
#[case::pattern_metric_without_a_pattern(
    json!({"kind": "metric", "metric": "pattern_per_1000_words", "threshold": 1}),
    "needs a `pattern`"
)]
#[case::pattern_on_another_metric(
    json!({"kind": "metric", "metric": "dash_per_1000_words", "threshold": 1, "pattern": "x"}),
    "reads a `pattern`"
)]
#[case::pattern_that_does_not_compile(
    json!({"kind": "metric", "metric": "pattern_per_1000_words", "threshold": 1, "pattern": "("}),
    "pattern"
)]
fn a_metric_rule_with_a_missing_or_misplaced_pattern_does_not_load(
    #[case] matcher: Value,
    #[case] reason: &str,
) {
    let file = common::category("cat", &[rule("m", &matcher, &json!({"scope": "document"}))]);
    let error = slopvac_rules::RuleSet::from_sources(
        &slopvac_model::PluginId::new("core").unwrap(),
        vec![file],
        &slopvac_rules::CompileOptions::default(),
    )
    .unwrap_err();
    assert!(error.to_string().contains(reason), "{error}");
}

#[test]
fn bold_spans_are_counted_per_thousand_prose_words_outside_code() {
    let rule = metric(
        "bold_spans_per_1000_words",
        5.0,
        "gt",
        &json!({"scope": "document"}),
    );
    // Two spans over four words.
    let doc = lint(&rule, "**one** **two** word word.\n");
    assert_eq!(hits(&doc), [(1, "Got 500.00 over 5.00.".to_owned())]);
    // A span in a code block is not markup.
    let doc = lint(&rule, "Word word word.\n\n```\n**a** **b**\n```\n");
    assert_eq!(hits(&doc), []);
}

#[test]
fn a_blank_line_does_not_break_a_run_of_bold_colon_bullets_but_text_does() {
    let rule = metric(
        "consecutive_bold_colon_bullets",
        3.0,
        "gte",
        &json!({"scope": "document"}),
    );
    let run = lint(&rule, "- **A:** x\n\n- **B:** y\n- __C__: z\n");
    assert_eq!(hits(&run), [(1, "Got 3.00 over 3.00.".to_owned())]);
    let broken = lint(&rule, "- **A:** x\n- **B:** y\n\nText.\n\n- **C:** z\n");
    assert_eq!(hits(&broken), []);
}

#[test]
fn the_comparison_decides_which_side_of_the_threshold_reports() {
    // Two words in the sentence.
    for (comparison, threshold, reported) in [
        ("gt", 2.0, false),
        ("gte", 2.0, true),
        ("lt", 2.0, false),
        ("lte", 2.0, true),
        ("lt", 3.0, true),
        ("gt", 1.0, true),
    ] {
        let rule = metric(
            "sentence_words",
            threshold,
            comparison,
            &json!({"scope": "sentence"}),
        );
        let doc = lint(&rule, "Two words.\n");
        assert_eq!(
            !doc.findings.is_empty(),
            reported,
            "{comparison} {threshold}"
        );
    }
}

#[test]
fn a_directive_suppresses_a_metric_finding_on_the_line_it_covers() {
    let text = "<!-- slopvac-disable-next-line -->\nThis second sentence has six words.\n\n\
                This third sentence has six words.\n";
    let doc = lint(&gt("sentence_words", 5.0), text);
    assert_eq!(hits(&doc), [(4, "Got 6 over 5.".to_owned())]);
}

#[test]
fn a_metric_the_engine_does_not_measure_is_reported_as_not_run() {
    let doc = lint(&gt("syllables_per_word", 2.0), "Anything at all.\n");
    assert!(doc.findings.is_empty());
    assert_eq!(doc.unchecked.len(), 1);
    assert!(
        doc.unchecked[0]
            .message
            .as_str()
            .starts_with("1 active metric rule(s) did not run")
    );
}

#[test]
fn a_zero_threshold_falls_back_to_the_word_cap_of_the_sentence_text_type() {
    let rule = gt("sentence_words", 0.0);
    // Procedural: 24 words against the cap of 20.
    let procedural = "Open the valve and then close the door and then check the gauge and then record \
                      the reading in the log for the shift.\n";
    assert_eq!(
        hits(&lint(&rule, procedural)),
        [(1, "Got 24 over 20.".to_owned())]
    );
    // Descriptive: 24 words are under its cap of 25, and 26 are over.
    let under = "The valve controls the flow of water through the main pipe and the gauge shows the \
                 pressure of the water in the pipe.\n";
    assert_eq!(hits(&lint(&rule, under)), []);
    let over = "The valve controls the flow of water through the main pipe and the gauge shows the \
                pressure of the water in the pipe at all times.\n";
    assert_eq!(
        hits(&lint(&rule, over)),
        [(1, "Got 26 over 25.".to_owned())]
    );
}

#[test]
fn a_rule_that_excludes_headings_does_not_report_a_long_heading() {
    let rule = metric(
        "sentence_words",
        3.0,
        "gt",
        &json!({"scope": "sentence", "exclude_blocks": ["heading"]}),
    );
    let doc = lint(
        &rule,
        "# This heading has six words.\n\nThis body has five.\n",
    );
    assert_eq!(hits(&doc), [(3, "Got 4 over 3.".to_owned())]);
}

#[test]
fn a_context_gate_selects_the_sentences_a_metric_reads() {
    let text = "You must open the valve now.\n\nWe open the valve now.\n";
    let skip = metric(
        "sentence_words",
        3.0,
        "gt",
        &json!({"scope": "sentence", "contexts": {"skip": ["requirement"]}}),
    );
    assert_eq!(hits(&lint(&skip, text)), [(3, "Got 5 over 3.".to_owned())]);
    let only = metric(
        "sentence_words",
        3.0,
        "gt",
        &json!({"scope": "sentence", "contexts": {"only": ["requirement"]}}),
    );
    assert_eq!(hits(&lint(&only, text)), [(1, "Got 6 over 3.".to_owned())]);
}

#[test]
fn an_exception_detector_drops_the_metric_finding_it_covers() {
    let rule = metric(
        "sentence_words",
        3.0,
        "gt",
        &json!({"scope": "sentence",
                "exceptions": [{"name": "requirement", "detector": "requirement"}]}),
    );
    let doc = lint(
        &rule,
        "You must open the valve now.\n\nWe open the valve now.\n",
    );
    assert_eq!(hits(&doc), [(3, "Got 5 over 3.".to_owned())]);
}
fn paragraph_rule(extra: &Value) -> Value {
    let mut extra = extra.clone();
    extra["scope"] = json!("paragraph");
    metric("paragraph_sentences", 2.0, "gt", &extra)
}

// The first paragraph sits in a section tagged `change-note`, the second does not.
const SECTIONS: &str =
    "# Doc\n\n## Breaking changes\n\nOne. Two. Three.\n\n## Other\n\nOne. Two. Three.\n";

#[test]
fn a_context_gate_selects_the_paragraphs_a_metric_reads() {
    let skip = paragraph_rule(&json!({"contexts": {"skip": ["change-note"]}}));
    assert_eq!(
        hits(&lint(&skip, SECTIONS)),
        [(9, "Got 3 over 2.".to_owned())]
    );
    let only = paragraph_rule(&json!({"contexts": {"only": ["change-note"]}}));
    assert_eq!(
        hits(&lint(&only, SECTIONS)),
        [(5, "Got 3 over 2.".to_owned())]
    );
}

#[test]
fn an_exception_detector_drops_the_paragraph_finding_it_covers() {
    let rule = paragraph_rule(
        &json!({"exceptions": [{"name": "change-note", "detector": "change-note"}]}),
    );
    assert_eq!(
        hits(&lint(&rule, SECTIONS)),
        [(9, "Got 3 over 2.".to_owned())]
    );
}

#[test]
fn an_unguarded_paragraph_rule_reports_both_paragraphs() {
    let doc = lint(&paragraph_rule(&json!({})), SECTIONS);
    assert_eq!(hits(&doc).len(), 2);
}

#[test]
fn the_quotation_detector_drops_a_metric_finding_for_a_wholly_quoted_sentence() {
    let rule = metric(
        "multiword_noun_words",
        3.0,
        "gt",
        &json!({"scope": "sentence",
                "exceptions": [{"name": "quotation", "detector": "quotation"}]}),
    );
    let stack = "The container orchestration platform migration strategy.";
    let text = format!("Never write \"{stack}\" here.\n\n\"{stack}\"\n\n{stack}\n");
    let doc = lint(&rule, &text);
    // Line 1 is one sentence with a quotation inside it; line 3 is wholly quoted.
    assert_eq!(hits(&doc).iter().map(|h| h.0).collect::<Vec<_>>(), [1, 5]);
}

#[test]
fn a_huge_threshold_is_shown_whole_with_the_clause_offset() {
    // Zero boundaries is below 1e20. The limit is 1e20 + 1 clauses, which f64 cannot tell
    // from 1e20, and it must not overflow.
    let rule = metric(
        "clause_boundaries",
        1e20,
        "lt",
        &json!({"scope": "sentence"}),
    );
    let doc = lint(&rule, "One clause only.\n");
    assert_eq!(
        hits(&doc),
        [(1, "Got 1 over 100000000000000000000.".to_owned())]
    );
    let rule = metric(
        "paragraph_sentences",
        1e20,
        "lt",
        &json!({"scope": "paragraph"}),
    );
    let doc = lint(&rule, "One. Two.\n");
    assert_eq!(
        hits(&doc),
        [(1, "Got 2 over 100000000000000000000.".to_owned())]
    );
}

#[test]
fn a_sentence_that_opens_with_a_code_span_is_not_merged_into_the_one_before() {
    let engine = slopvac_engine::Engine::new(vec![common::core_set()], common::settings()).unwrap();
    let text = "The Action rows, the hook row and behavior:uvx-install take only the pytest tag, \
                and every other row takes only the Rust tag. `pending.toml` lists the pending \
                rows with their owner beads, and `tests/contract/test_compat_matrix.py` keeps \
                it equal to the matrix.\n";
    let doc = engine
        .lint(&slopvac_engine::Input::markdown("a.md", text))
        .unwrap();
    let long: Vec<String> = doc
        .findings
        .iter()
        .filter(|f| f.rule_id().to_string().ends_with("sentence-length"))
        .map(|f| f.message().as_str().to_owned())
        .collect();
    assert_eq!(long, Vec::<String>::new());
}

#[test]
fn a_code_span_after_a_sentence_end_keeps_its_word_in_the_document_count() {
    let engine = slopvac_engine::Engine::new(vec![common::core_set()], common::settings()).unwrap();
    for (text, words, sentences) in [
        ("Run this command. `slopvac`\n", 4, 1),
        ("Run this command. `slopvac` `lint`\n", 5, 1),
        ("Run this command. `slopvac` lints it.\n", 6, 2),
        ("`tool`. `lint` runs.\n", 3, 1),
    ] {
        let doc = engine
            .lint(&slopvac_engine::Input::markdown("a.md", text))
            .unwrap();
        assert_eq!((doc.words, doc.sentences), (words, sentences), "{text:?}");
    }
}

#[rstest]
#[case::with_a_why(json!({"scope": "sentence", "why": "Long sentences lose readers."}), Some("Long sentences lose readers."))]
#[case::without_one(json!({"scope": "sentence"}), None)]
fn a_metric_finding_carries_its_rules_why(#[case] extra: Value, #[case] why: Option<&str>) {
    let doc = lint(
        &metric("sentence_words", 5.0, "gt", &extra),
        "This sentence has six words here.\n",
    );
    let found: Vec<_> = doc
        .findings
        .iter()
        .map(|f| f.why().map(slopvac_model::NonEmptyString::as_str))
        .collect();
    assert_eq!(found, [why]);
}
