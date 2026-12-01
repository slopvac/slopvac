#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]
//! Fixes in a standalone HTML file: the lint run offers a fix only when the text it makes
//! keeps the markup of the file, and the fix run applies the same fixes.
mod common;

use std::error::Error;
use std::path::PathBuf;

use common::{rule, settings};
use proptest::prelude::*;
use rstest::rstest;
use serde_json::{Value, json};
use slopvac_engine::{Engine, Input, fix_document};
use slopvac_model::{Document, PackId};
use slopvac_parse::HtmlView;
use slopvac_rules::{CompileOptions, RuleSet};

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

/// An engine whose one rule, `acme:style.swap`, has the `substitutions` table.
fn engine(substitutions: &Value) -> TestResult<Engine> {
    let category = json!({
        "schema_version": 3, "id": "style", "title": "t", "description": "d",
        "rules": [rule(
            "swap",
            &json!({"kind": "substitution", "substitutions": substitutions}),
            &json!({}),
        )],
    });
    let set = RuleSet::from_sources(
        &PackId::new("acme")?,
        vec![(PathBuf::from("style.json"), category.to_string())],
        &CompileOptions::default(),
    )?;
    Ok(Engine::new(vec![set], settings())?)
}

/// For each finding of the rule, whether it carries a fix.
fn offered(doc: &Document) -> Vec<bool> {
    doc.findings
        .iter()
        .filter(|f| f.rule_id.as_str() == "acme:style.swap")
        .map(|f| f.fix.is_some())
        .collect()
}

/// The lint of `html` with `delta` swapped for `to`, and the text a fix run makes of it.
fn run(word: &str, to: &str, html: &str) -> TestResult<(Vec<bool>, String)> {
    let engine = engine(&json!({ word: to }))?;
    let input = Input::html("page.html", html);
    let doc = engine.lint(&input)?;
    let report = fix_document(&engine, &input, &doc, None)?;
    Ok((offered(&doc), report.text))
}

#[rstest]
#[case::a_paragraph("<p>We use delta now.</p>", "<p>We use d now.</p>")]
#[case::after_a_reference("<p>Tom &amp; delta</p>", "<p>Tom &amp; d</p>")]
#[case::in_svg_text(
    "<svg><text>We use delta</text></svg>",
    "<svg><text>We use d</text></svg>"
)]
#[case::after_a_literal_less_than("<p>a < delta</p>", "<p>a < d</p>")]
#[case::with_a_byte_order_mark("\u{feff}<p>delta</p>", "\u{feff}<p>d</p>")]
fn a_fix_in_text_applies(#[case] html: &str, #[case] want: &str) -> TestResult {
    let (fixes, text) = run("delta", "d", html)?;
    assert_eq!(fixes, [true]);
    assert_eq!(text, want);
    Ok(())
}

#[test]
fn a_replacement_is_written_with_character_references() -> TestResult {
    let (fixes, text) = run("delta", "a<b & c>", "<p>We use delta.</p>")?;
    assert_eq!(fixes, [true]);
    assert_eq!(text, "<p>We use a&lt;b &amp; c&gt;.</p>");
    Ok(())
}

/// Hazard 1 of slopvac-8l4.3.92: text next to an edit turns into markup. A `<` before a
/// digit is text, and a `&` before a digit is not a reference, until the replacement
/// supplies a tag or reference name.
#[rstest]
#[case::a_tag("<p>a <1delta x</p>", "b")]
#[case::a_reference("<p>R&1delta x</p>", "amp")]
fn a_fix_that_makes_markup_is_not_offered(#[case] html: &str, #[case] to: &str) -> TestResult {
    let (fixes, text) = run("1delta", to, html)?;
    assert_eq!(fixes, [false]);
    assert_eq!(text, html);
    Ok(())
}

/// Hazard 2: HTML shows a reference in these as written, so a replacement that needs one is
/// not offered, and one that needs none still is.
#[rstest]
#[case::cdata("<svg><text><![CDATA[We use delta]]></text></svg>")]
#[case::xmp("<xmp>We use delta</xmp>")]
#[case::plaintext("<plaintext>We use delta")]
fn text_shown_as_written_takes_no_reference(#[case] html: &str) -> TestResult {
    assert_eq!(run("delta", "a&b", html)?, (vec![false], html.to_owned()));
    let (fixes, text) = run("delta", "d", html)?;
    assert_eq!(fixes, [true]);
    assert_eq!(text, html.replace("delta", "d"));
    Ok(())
}

/// Hazard 5: the address scan reads the decoded text, across inline markup and character
/// references.
#[rstest]
#[case::a_url_part_in_inline_markup("<p>see https://x.example/<b>delta</b></p>")]
#[case::an_email_with_a_reference("<p>mail me&#64;delta.example</p>")]
#[case::a_www_host_in_inline_markup("<p>see www.<i>delta</i>.example</p>")]
fn an_address_split_by_markup_is_not_fixed(#[case] html: &str) -> TestResult {
    assert_eq!(run("delta", "d", html)?, (vec![false], html.to_owned()));
    Ok(())
}

#[test]
fn a_word_after_an_address_and_a_space_is_fixed() -> TestResult {
    let html = "<p>see https://x.example/ <b>delta</b></p>";
    assert_eq!(
        run("delta", "d", html)?,
        (vec![true], html.replace("delta", "d"))
    );
    Ok(())
}

#[rstest]
#[case::an_attribute(r#"<p title="delta">a delta</p>"#)]
#[case::a_comment("<p>a delta<!-- delta --></p>")]
#[case::code("<p>a delta <code>delta</code></p>")]
fn only_text_is_edited(#[case] html: &str) -> TestResult {
    let (_, text) = run("delta", "d", html)?;
    assert_eq!(text, html.replacen("a delta", "a d", 1));
    Ok(())
}

/// A fix the lint offers is one a client may apply alone, and the fix run applies no fix
/// the lint did not offer. Two fixes that each leave white space would together leave a
/// text node of white space only, which the markup check refuses, so the fix run takes
/// only the first.
#[test]
fn the_fix_run_applies_offered_fixes_that_keep_the_markup_together() -> TestResult {
    let html = "<p>delta omega</p>";
    let engine = engine(&json!({"delta": " ", "omega": " "}))?;
    let input = Input::html("page.html", html);
    let doc = engine.lint(&input)?;
    let report = fix_document(&engine, &input, &doc, None)?;
    assert_eq!(offered(&doc), [true, true]);
    assert_eq!(report.applied, 1);
    assert_eq!(report.text, "<p>  omega</p>");
    Ok(())
}

/// Two fixes 64 spaces apart fall in one check group. Together they leave only white
/// space, so the group fails. Each is safe alone, so the lint offers both: a check of one
/// fix never carries the other.
#[test]
fn fixes_in_one_group_are_offered_when_each_is_safe_alone() -> TestResult {
    let html = format!("<p>delta{}omega</p>", " ".repeat(64));
    let engine = engine(&json!({"delta": " ", "omega": " "}))?;
    let input = Input::html("page.html", &html);
    let doc = engine.lint(&input)?;
    assert_eq!(offered(&doc), [true, true]);
    let report = fix_document(&engine, &input, &doc, None)?;
    assert_eq!(report.applied, 1);
    assert_eq!(report.text, html.replacen("delta", " ", 1));
    Ok(())
}

/// Where a browser puts text in a table depends on whether it is white space, so no fix
/// edits text in table context. Text in a cell is not in table context.
#[rstest]
#[case::moved_out_of_a_table("<table><tr><td>a</td></tr>delta x</table>", false)]
#[case::in_a_cell("<table><tr><td>delta x</td></tr></table>", true)]
fn text_in_table_context_gets_no_fix(#[case] html: &str, #[case] fixed: bool) -> TestResult {
    let (fixes, _) = run("delta", "d", html)?;
    assert_eq!(fixes, [fixed]);
    Ok(())
}

/// The checks of one page parse it again at most a few times over. A page of ten thousand
/// paragraphs finishes in bounded time: when its fixes are safe the lint offers them all,
/// and when every fix breaks the markup the checks stop at the budget and offer none.
#[rstest]
#[case::safe_fixes("<p>We use delta now.</p>\n", "delta", "d", true)]
#[case::fixes_that_make_a_tag("<p>a <1delta x</p>\n", "1delta", "b", false)]
fn a_large_page_is_checked_in_bounded_time(
    #[case] paragraph: &str,
    #[case] word: &str,
    #[case] to: &str,
    #[case] safe: bool,
) -> TestResult {
    let html = paragraph.repeat(10_000);
    let engine = engine(&json!({ word: to }))?;
    let start = std::time::Instant::now();
    let doc = engine.lint(&Input::html("page.html", &html))?;
    assert!(start.elapsed() < std::time::Duration::from_secs(60));
    let fixes = offered(&doc);
    assert_eq!(fixes.len(), 10_000);
    assert!(fixes.iter().all(|&fix| fix == safe));
    Ok(())
}

const FRAGMENTS: &[&str] = &[
    "<p>",
    "</p>",
    "<b>",
    "</b>",
    "<table>",
    "<td>",
    "</table>",
    "<svg>",
    "</svg>",
    "<text>",
    "<![CDATA[",
    "]]>",
    "<xmp>",
    "</xmp>",
    "<!--",
    "-->",
    "<",
    "&",
    "&amp;",
    " ",
    "\n",
    "delta",
    " delta ",
    "x",
    "1",
    "https://x.example/",
    "@",
];

const REPLACEMENTS: &[&str] = &["", " ", "d", "b", "amp", "a<b", "x&y", "--", "!", "1"];

fn page() -> impl Strategy<Value = String> {
    prop::collection::vec(prop::sample::select(FRAGMENTS), 1..20).prop_map(|parts| parts.concat())
}

/// `source` with the edits of the given fixes applied.
fn apply(source: &str, edits: &[(std::ops::Range<usize>, String)]) -> String {
    let mut out = String::new();
    let mut at = 0;
    for (range, text) in edits {
        out.push_str(&source[at..range.start]);
        out.push_str(text);
        at = range.end;
    }
    out.push_str(&source[at..]);
    out
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// Every fix the lint offers keeps the markup alone, and the text of the fix run keeps
    /// it with all the fixes it applied.
    #[test]
    fn every_offered_fix_and_the_fix_run_keep_the_markup(
        html in page(),
        to in prop::sample::select(REPLACEMENTS),
    ) {
        let engine = engine(&json!({"delta": to})).expect("the engine builds");
        let input = Input::html("page.html", &html);
        let doc = engine.lint(&input).expect("the page lints");
        let before = HtmlView::new(&html).expect("the page parses");
        for fix in doc.findings.iter().filter_map(|f| f.fix.as_ref()) {
            let edits: Vec<_> = fix
                .edits()
                .iter()
                .map(|e| (e.span.start()..e.span.end(), e.text.clone()))
                .collect();
            let fixed = apply(&html, &edits);
            let after = HtmlView::new(&fixed).expect("the fixed page parses");
            let pairs: Vec<_> = edits.iter().map(|(r, t)| (r.clone(), t.as_str())).collect();
            prop_assert!(before.keeps_markup(&after, &pairs), "{:?} -> {:?}", html, fixed);
        }
        let report = fix_document(&engine, &input, &doc, None).expect("the fix run works");
        // The fix run applied the offered fixes it did not skip.
        let mut applied: Vec<(std::ops::Range<usize>, String)> = Vec::new();
        for finding in doc.findings.iter().filter(|f| {
            !report.skipped.iter().any(|s| s.start == f.start && s.rule_id == f.rule_id)
        }) {
            for e in finding.fix.iter().flat_map(slopvac_model::Fix::edits) {
                applied.push((e.span.start()..e.span.end(), e.text.clone()));
            }
        }
        applied.sort_by_key(|(r, _)| (r.start, r.end));
        prop_assert_eq!(&apply(&html, &applied), &report.text);
        let after = HtmlView::new(&report.text).expect("the fixed page parses");
        let pairs: Vec<_> = applied.iter().map(|(r, t)| (r.clone(), t.as_str())).collect();
        prop_assert!(before.keeps_markup(&after, &pairs), "{:?} -> {:?}", html, report.text);
    }
}
