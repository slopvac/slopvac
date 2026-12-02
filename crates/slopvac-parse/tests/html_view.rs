#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]
//! The fix view of a standalone HTML file: what a fix may edit, and the check that a fixed
//! text kept its markup.

use std::ops::Range;
use std::rc::Rc;

use html5ever::tendril::TendrilSink;
use html5ever::{ParseOpts, parse_document};
use markup5ever_rcdom::{Handle, NodeData, RcDom};
use proptest::prelude::*;
use rstest::rstest;
use slopvac_parse::{HtmlView, TextPiece};

/// The byte range of the first `needle` in `source`.
fn find(source: &str, needle: &str) -> Range<usize> {
    let at = source.find(needle).expect("the needle is in the source");
    at..at + needle.len()
}

/// `source` with `range` replaced by `text`.
fn apply(source: &str, range: &Range<usize>, text: &str) -> String {
    format!("{}{text}{}", &source[..range.start], &source[range.end..])
}

/// Whether the fix that replaces `range` of `source` with `text` passes the view's checks.
fn passes(source: &str, range: &Range<usize>, text: &str) -> bool {
    let before = HtmlView::new(source).expect("the source parses");
    let after = HtmlView::new(&apply(source, range, text)).expect("the fixed text parses");
    before.allows(range) && before.keeps_markup(&after, &[(range.clone(), text)])
}

#[rstest]
#[case::a_word("<p>We utilize it.</p>", "utilize", "use")]
#[case::a_word_after_a_reference("<p>Tom &amp; utilize</p>", "utilize", "use")]
#[case::text_with_references("<p>We utilize it.</p>", "utilize", "a &amp; b &lt;c&gt;")]
#[case::a_word_in_svg_text("<svg><text>We utilize it</text></svg>", "utilize", "use")]
#[case::a_literal_less_than_stays_text("<p>a < b utilize</p>", "utilize", "use")]
// HTML shows `&amp;` in `<xmp>` as written, so the bytes stay text.
#[case::a_reference_written_in_xmp("<xmp>We utilize it</xmp>", "utilize", "&amp;")]
#[case::a_reference_written_in_cdata(
    "<svg><text><![CDATA[utilize]]></text></svg>",
    "utilize",
    "&amp;"
)]
fn a_fix_that_changes_only_text_passes(
    #[case] source: &str,
    #[case] needle: &str,
    #[case] text: &str,
) {
    assert!(passes(source, &find(source, needle), text));
}

#[rstest]
// A literal `<` followed by a space is text. Removing the space makes a tag of the word.
#[case::a_tag_across_the_edit("<p>x < y</p>", " y", "b")]
#[case::a_comment_across_the_edit("<p>x < !y</p>", " !y", "!--y")]
// A literal `&` is text. A replacement that completes a reference name makes a reference.
#[case::a_reference_across_the_edit("<p>R& D</p>", " D", "amp;")]
#[case::a_legacy_reference_across_the_edit("<p>a &no x</p>", " x", "t")]
// A table moves text out of it, but keeps white space. Emptying the text moves the node.
#[case::foster_parented_text_emptied("<table><tr><td>a</td></tr>foo</table>", "foo", " ")]
// A text node that loses all its text is gone from the tree.
#[case::a_text_node_emptied("<p>very</p><p>b</p>", "very", "")]
// `&#32;` decodes to a space, so the text in the table becomes white space, which a table
// keeps where a browser would have moved the text out of it.
#[case::decoded_space_in_a_table("<div>A<table>&#32;X</table></div>", "X", " ")]
fn a_fix_that_changes_markup_fails(#[case] source: &str, #[case] needle: &str, #[case] text: &str) {
    assert!(!passes(source, &find(source, needle), text));
}

#[rstest]
#[case::a_tag("<p>a <b>b</b></p>", "<b>")]
#[case::an_attribute(r#"<p title="utilize">a</p>"#, "utilize")]
#[case::a_comment("<p>a<!-- utilize --></p>", "utilize")]
#[case::a_reference("<p>a &amp; b</p>", "amp")]
#[case::text_and_a_reference("<p>a &amp; b</p>", "a &")]
#[case::script("<script>utilize()</script><p>a</p>", "utilize")]
#[case::style("<style>p { utilize: 1 }</style><p>a</p>", "utilize")]
#[case::title("<title>utilize</title><p>a</p>", "utilize")]
#[case::code("<p>a <code>utilize</code></p>", "utilize")]
#[case::pre("<pre>utilize</pre>", "utilize")]
#[case::text_across_a_tag("<p>a<b>b</b></p>", "a<b>b")]
fn a_fix_may_not_edit_markup_or_hidden_text(#[case] source: &str, #[case] needle: &str) {
    let view = HtmlView::new(source).expect("the source parses");
    assert!(!view.allows(&find(source, needle)));
}

#[rstest]
#[case::template("<template>utilize</template><p>a</p>")]
// HTML ignores the slash of a self-closed template, so its content is not shown either.
#[case::self_closed_template("<p>a<template/>utilize</template></p>")]
#[case::self_closed_template_left_open("<p>a<template/>utilize</p>")]
fn template_content_is_not_editable(#[case] source: &str) {
    let view = HtmlView::new(source).expect("the source parses");
    assert!(!view.allows(&find(source, "utilize")));
}

#[test]
fn a_self_closed_template_in_svg_is_an_empty_element() {
    let source = "<svg><template/><text>utilize</text></svg>";
    let view = HtmlView::new(source).expect("the source parses");
    assert!(view.allows(&find(source, "utilize")));
}

#[rstest]
#[case::cdata("<svg><text><![CDATA[We utilize it]]></text></svg>")]
#[case::cdata_left_open("<svg><text><![CDATA[We utilize it")]
#[case::xmp("<xmp>We utilize it</xmp>")]
#[case::iframe("<iframe>We utilize it</iframe>")]
#[case::noembed("<noembed>We utilize it</noembed>")]
// A `<noframes>` before the body would go into the head, which is hidden.
#[case::noframes("<p>a</p><noframes>We utilize it</noframes>")]
#[case::plaintext("<plaintext>We utilize it")]
fn text_that_html_shows_as_written_is_marked(#[case] source: &str) {
    let view = HtmlView::new(source).expect("the source parses");
    let word = find(source, "utilize");
    assert!(view.allows(&word));
    assert!(view.shows_as_written(&word));
}

#[rstest]
#[case::paragraph("<p>We utilize it</p>")]
#[case::text_after_cdata("<svg><text><![CDATA[a]]>We utilize it</text></svg>")]
#[case::textarea("<textarea>We utilize it</textarea>")]
fn text_that_html_decodes_is_not_marked(#[case] source: &str) {
    let view = HtmlView::new(source).expect("the source parses");
    assert!(!view.shows_as_written(&find(source, "utilize")));
}

/// The CDATA lookup does work in proportion to the text, not to its square: doubling the
/// sections less than triples the ranges looked at.
#[test]
fn the_cdata_lookup_grows_with_the_text() {
    let work = |n: usize| {
        let source = format!("<svg><text>{}</text></svg>", "<![CDATA[a]]>".repeat(n));
        let before = slopvac_parse::cdata_work();
        let view = HtmlView::new(&source).expect("the source parses");
        assert!(view.shows_as_written(&(source.len() - 17..source.len() - 16)));
        slopvac_parse::cdata_work() - before
    };
    let (small, large) = (work(2_000), work(4_000));
    assert!(large < 3 * small, "{small} then {large}");
}

#[test]
fn a_byte_order_mark_is_not_text() {
    let source = "\u{feff}<p>We utilize it</p>";
    let view = HtmlView::new(source).expect("the source parses");
    assert!(view.allows(&find(source, "utilize")));
    assert!(!view.allows(&(0..3)));
}

#[test]
fn pieces_say_where_text_runs_on() {
    // The space after `</b>` is bytes 35 to 36.
    let source = "<p>see http://a.example/<b>path</b> &amp;</p><p>next</p><script>x</script>";
    let view = HtmlView::new(source).expect("the source parses");
    let piece = |needle: &str, decoded: Option<&str>, joined| TextPiece {
        src: find(source, needle),
        decoded: decoded.map(str::to_owned),
        joined,
    };
    assert_eq!(
        view.pieces(),
        [
            piece("see http://a.example/", None, false),
            piece("path", None, true),
            TextPiece {
                src: 35..36,
                decoded: None,
                joined: true,
            },
            piece("&amp;", Some("&"), true),
            piece("next", None, false),
        ]
    );
}

/// The tree html5ever builds for `source`, with the text of each text node left out. Two
/// texts with the same outline differ only in the content of text nodes.
fn outline(source: &str) -> Vec<String> {
    let dom = parse_document(RcDom::default(), ParseOpts::default()).one(source);
    let mut out = Vec::new();
    let mut stack: Vec<Option<Handle>> = vec![Some(dom.document)];
    while let Some(next) = stack.pop() {
        let Some(node) = next else {
            out.push("close".to_owned());
            continue;
        };
        match &node.data {
            NodeData::Document => out.push("document".to_owned()),
            NodeData::Doctype { name, .. } => out.push(format!("doctype {name}")),
            NodeData::Text { .. } => out.push("text".to_owned()),
            NodeData::Comment { contents } => out.push(format!("comment {contents}")),
            NodeData::ProcessingInstruction { target, contents } => {
                out.push(format!("pi {target} {contents}"));
            }
            NodeData::Element {
                name,
                attrs,
                template_contents,
                ..
            } => {
                let attrs: Vec<String> = attrs
                    .borrow()
                    .iter()
                    .map(|a| format!("{}={}", a.name.local, a.value))
                    .collect();
                out.push(format!("<{:?} {} {attrs:?}", name.ns, name.local));
                if let Some(contents) = template_contents.borrow().as_ref() {
                    stack.push(Some(Rc::clone(contents)));
                }
            }
        }
        stack.push(None);
        for child in node.children.borrow().iter().rev() {
            stack.push(Some(Rc::clone(child)));
        }
    }
    out
}

const FRAGMENTS: &[&str] = &[
    "&#32;",
    "<p>",
    "</p>",
    "<b>",
    "</b>",
    "<table>",
    "<tr>",
    "<td>",
    "</table>",
    "<svg>",
    "</svg>",
    "<text>",
    "<![CDATA[",
    "]]>",
    "<template>",
    "<template/>",
    "</template>",
    "<script>",
    "</script>",
    "<!--",
    "-->",
    "<xmp>",
    "</xmp>",
    "<title>",
    "</title>",
    "&amp;",
    "&",
    "<",
    "</",
    "<!",
    " ",
    "\n",
    "word",
    "a",
    "lt",
    "amp",
    "x",
    ";",
];

const REPLACEMENTS: &[&str] = &[
    "", " ", "b", "p", "lt", "amp;", "/", "!", "!--", "?", "#", ";", "x y", "&amp;", "&lt;",
    "&gt;", "\n",
];

/// Generated markup after a paragraph of prose. The paragraph comes first, so it sits in the
/// body outside any table, raw text or comment, and every document has text a fix may edit.
fn document() -> impl Strategy<Value = String> {
    prop::collection::vec(prop::sample::select(FRAGMENTS), 1..24)
        .prop_map(|parts| format!("<p>prose</p>{}", parts.concat()))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    /// A fix that passes the view keeps the tree a browser builds, apart from the text of
    /// text nodes. The reference is html5ever's own tokenizer and tree, not the view's.
    #[test]
    fn a_fix_that_passes_keeps_the_browser_tree(
        source in document(),
        pick in any::<prop::sample::Index>(),
        start in any::<prop::sample::Index>(),
        len in 0_usize..6,
        text in prop::sample::select(REPLACEMENTS),
    ) {
        let before = HtmlView::new(&source).expect("the source parses");
        prop_assume!(!before.editable().is_empty());
        let range = pick.get(before.editable()).clone();
        let from = range.start + start.index(range.len());
        let edit = from..(from + len).min(range.end);
        let fixed = apply(&source, &edit, text);
        let after = HtmlView::new(&fixed).expect("the fixed text parses");
        if before.keeps_markup(&after, &[(edit.clone(), text)]) {
            prop_assert_eq!(outline(&source), outline(&fixed), "{:?} -> {:?}", source, fixed);
        }
    }
}
