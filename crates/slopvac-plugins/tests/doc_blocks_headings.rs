//! The heading constructions that open a contract section in the shared `doc_blocks` reader.
//! Only a one-line top-level ATX heading whose raw title is the exact title may open a section.
//! Any markup that the parser folds into the same inline text, such as an entity, an escape,
//! emphasis, a link, a code span, inline HTML or a Setext underline, must not.

#[path = "doc_blocks/mod.rs"]
mod doc_blocks;

use doc_blocks::{Section, scan, section_text};
use rstest::rstest;

const SECTION: Section = Section {
    level: 2,
    title: "10. Error codes",
    prefix: "generated",
    label: "section 10",
    indents: &[""],
};

/// A document whose only open question is the heading under test.
fn doc(heading: &str) -> String {
    format!(
        "# P\n\n{heading}\n<!-- generated:x begin -->\na\n<!-- generated:x end -->\n## 11. Next\n"
    )
}

/// Whether `heading` opens the section, by both readers, which must agree.
fn opens(heading: &str) -> bool {
    let doc = doc(heading);
    let by_scan = scan(&doc, &SECTION).is_ok();
    let by_text = section_text(&doc, &SECTION).is_some();
    assert_eq!(by_scan, by_text, "the readers disagree on {heading:?}");
    by_scan
}

#[rstest]
#[case::plain("## 10. Error codes")]
#[case::one_leading_space(" ## 10. Error codes")]
#[case::three_leading_spaces("   ## 10. Error codes")]
#[case::closing_run("## 10. Error codes ##")]
#[case::closing_run_after_a_tab("## 10. Error codes\t##")]
#[case::tab_after_the_marker("##\t10. Error codes")]
#[case::trailing_tab("## 10. Error codes\t")]
#[case::extra_spaces("##   10. Error codes   ")]
fn a_canonical_atx_heading_opens_the_section(#[case] heading: &str) {
    assert!(opens(heading), "{heading:?}");
}

#[rstest]
#[case::inline_html("## <span>10. Error codes</span>")]
#[case::entity_for_a_character("## 10&#46; Error codes")]
#[case::entity_for_a_letter("## 10. Er&#114;or codes")]
#[case::backslash_escape("## 10\\. Error codes")]
#[case::backslash_before_a_letter("## 10. \\Error codes")]
#[case::escaped_trailing_hash("## 10. Error codes\\#")]
#[case::emphasis_around("## *10. Error codes*")]
#[case::strong_around("## **10. Error codes**")]
#[case::emphasis_inside("## 10. Er**ror** codes")]
#[case::link("## [10. Error codes](x)")]
#[case::link_reference("## [10. Error codes]")]
#[case::inline_code("## `10. Error codes`")]
#[case::code_span_inside("## 10. `Error` codes")]
#[case::setext_one_line("10. Error codes\n---")]
#[case::setext_level_two_with_equals("10. Error codes\n===")]
#[case::setext_two_lines("10. Error\ncodes\n---")]
#[case::non_breaking_space("## 10. Error codes\u{a0}")]
#[case::inner_non_breaking_space("## 10. Error\u{a0}codes")]
#[case::unicode_look_alike("## 10. \u{415}rror codes")]
#[case::closing_run_without_a_blank("## 10. Error codes#")]
#[case::four_leading_spaces("    ## 10. Error codes")]
#[case::block_quote("> ## 10. Error codes")]
#[case::list_item("- ## 10. Error codes")]
fn a_heading_that_is_not_the_raw_title_does_not_open_the_section(#[case] heading: &str) {
    assert!(!opens(heading), "{heading:?}");
}
