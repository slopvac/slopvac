//! Inputs on which `markdown` 1.0.0 panicked, read through the public entry points. Each one
//! parses or returns an MDX syntax error; none is a contained parser failure
//! (`ParseError::Parser`), the error a panic becomes.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use markdown::mdast::{AttributeContent, AttributeValue, Node};
use markdown::{ParseOptions, to_mdast};
use rstest::rstest;
use slopvac_model::Span;
use slopvac_parse::{ParseError, mdx_syntax_spans, parse_html, parse_markdown, parse_mdx};

fn whole(source: &str) -> Span {
    Span::new(0, source.len()).unwrap()
}

/// The value of the first attribute of the first JSX element in `node`.
fn first_attribute(node: &Node) -> Option<String> {
    let attributes = match node {
        Node::MdxJsxTextElement(element) => Some(&element.attributes),
        Node::MdxJsxFlowElement(element) => Some(&element.attributes),
        _ => None,
    };
    if let Some(AttributeContent::Property(property)) = attributes.and_then(|a| a.first())
        && let Some(AttributeValue::Literal(value)) = &property.value
    {
        return Some(value.clone());
    }
    node.children()?.iter().find_map(first_attribute)
}

/// A character reference with no `;` at the end of a JSX attribute value read past the end
/// of the value (`util/character_reference.rs:196`, markdown-rs#265). The value keeps the
/// text as written, as mdast-util-mdx-jsx does.
#[rstest]
#[case::abbreviation("<abbr title=\"AT&T\">AT&T</abbr> is a company.\n", "AT&T")]
#[case::minimal("<a b=\"&a\">x</a>\n", "&a")]
#[case::named("<a b='&amp' />.\n", "&amp")]
fn a_reference_with_no_semicolon_ends_an_attribute_value(
    #[case] source: &str,
    #[case] value: &str,
) {
    assert!(parse_mdx(source, whole(source)).is_ok(), "{source:?}");
    assert!(
        mdx_syntax_spans(source, whole(source)).is_ok(),
        "{source:?}"
    );
    let tree = to_mdast(source, &ParseOptions::mdx()).unwrap();
    assert_eq!(first_attribute(&tree).as_deref(), Some(value));
}

/// The input `parse_document` found, `<a b="&a">` with no closing tag: an MDX syntax error,
/// not a parser failure.
#[test]
fn an_unclosed_element_with_the_reference_is_a_syntax_error() {
    let source = "<a b=\"&a\">";
    let result = parse_mdx(source, whole(source));
    assert!(matches!(result, Err(ParseError::Mdx(_))), "{result:?}");
}

/// What `parse_document` runs for a fuzz input: the first byte picks the entry point and the
/// start of the body, the rest is the document.
fn replay(seed: &[u8]) -> Vec<Result<(), ParseError>> {
    let (&selector, rest) = seed.split_first().unwrap();
    let source = std::str::from_utf8(rest).unwrap();
    let start = if selector & 0b1000 == 0 {
        0
    } else {
        usize::from(selector >> 4) % (source.len() + 1)
    };
    let body = Span::new(start, source.len()).unwrap();
    let picked = match selector & 0b11 {
        0 => parse_markdown(source, body).map(drop),
        1 => parse_mdx(source, body).map(drop),
        2 => mdx_syntax_spans(source, body).map(drop),
        _ => parse_html(source, body).map(drop),
    };
    let all = whole(source);
    vec![
        picked,
        parse_mdx(source, all).map(drop),
        mdx_syntax_spans(source, all).map(drop),
    ]
}

/// The `fuzz/seeds/parse_document/rv-panic-*` inputs, copied here so a change to them
/// rebuilds this crate. `markdown` 1.0.0 panicked on each one in `to_mdast`, at lines 193,
/// 1277, 1817 and 1819, at the `debug_assert_eq!` of line 160, or in
/// `util/character_reference.rs`. Each now parses or is an MDX syntax error.
#[rstest]
#[case(include_bytes!("../fixtures/parse-document/rv-panic-0b30e1e0c8209a35fd44464f7255cb018a6a712e"))]
#[case(include_bytes!("../fixtures/parse-document/rv-panic-22a20801bc5dd27aa199713efcc606621787b19a"))]
#[case(include_bytes!("../fixtures/parse-document/rv-panic-24d1e8bf7264c09fe8b3c6a8168c4d7e4d639904"))]
#[case(include_bytes!("../fixtures/parse-document/rv-panic-27156a606bf1c53fa005e9620dd591f5c407b070"))]
#[case(include_bytes!("../fixtures/parse-document/rv-panic-344aa588808f60139d8a067bc94945fe84745d11"))]
#[case(include_bytes!("../fixtures/parse-document/rv-panic-3e89200fff3d19a8033a373f3a5ae6094f1b4e78"))]
#[case(include_bytes!("../fixtures/parse-document/rv-panic-608b550a4d3afa2d00da5f800a6d41b86660b0fd"))]
#[case(include_bytes!("../fixtures/parse-document/rv-panic-66ba5b9bc8d8a9ed7fa54b9e19858c96329bd08b"))]
#[case(include_bytes!("../fixtures/parse-document/rv-panic-8876287c440a163b5092f9fd23942e85a65a673e"))]
#[case(include_bytes!("../fixtures/parse-document/rv-panic-b582624864ba01ac257772f77b732bea5260641e"))]
#[case(include_bytes!("../fixtures/parse-document/rv-panic-ba3dad8f104bcc858791f2b3dde3de07b43baff3"))]
#[case(include_bytes!("../fixtures/parse-document/rv-panic-bfeeb953be18785f333ed3464bb6379876743c2a"))]
#[case(include_bytes!("../fixtures/parse-document/rv-panic-dae2ca88002a2086509ac93de8f1982d1e9953d4"))]
fn a_fuzz_seed_is_never_a_parser_failure(#[case] seed: &[u8]) {
    for result in replay(seed) {
        assert!(!matches!(result, Err(ParseError::Parser)), "{result:?}");
    }
}

/// The depth and text of every heading in `node`, in document order.
fn headings(node: &Node) -> Vec<(u8, String)> {
    let mut found = Vec::new();
    if let Node::Heading(heading) = node {
        found.push((heading.depth, node.to_string()));
    }
    for child in node.children().into_iter().flatten() {
        found.extend(headings(child));
    }
    found
}

/// Setext underlines after an underline that follows no paragraph (markdown-rs#287, the
/// input of markdown-rs#208): `to_mdast.rs:193`, "Cannot push to non-parent". As the
/// spec reads, the second line underlines the first and the last underlines the two lines
/// before it.
#[test]
fn stacked_setext_underlines_parse() {
    let source = "=\n=\n=\na\n=\n";
    assert!(parse_mdx(source, whole(source)).is_ok());
    assert!(mdx_syntax_spans(source, whole(source)).is_ok());
    let tree = to_mdast(source, &ParseOptions::mdx()).unwrap();
    assert_eq!(
        headings(&tree),
        [(1, "=".to_owned()), (1, "=\na".to_owned())]
    );
}

/// An MDX JSX tag left open in setext heading text: `to_mdast.rs:1277`, "expected heading on
/// stack". The underline handler walks up to the heading (markdown-rs#219, whose inputs are the
/// `hi_` cases), and the heading exit reports the unclosed tag.
#[rstest]
#[case::fuzz_seed("<>\t -\n --")]
#[case::hi_fragment("Hi <>\n======")]
#[case::hi_element("Hi <a>\n======")]
fn an_unclosed_tag_in_setext_heading_text_is_a_syntax_error(#[case] source: &str) {
    let result = parse_mdx(source, whole(source));
    assert!(matches!(result, Err(ParseError::Mdx(_))), "{result:?}");
    let message = to_mdast(source, &ParseOptions::mdx()).unwrap_err();
    assert_eq!(message.rule_id.as_str(), "end-tag-mismatch", "{message}");
}

/// The title of the first link in `node`.
fn first_title(node: &Node) -> Option<String> {
    if let Node::Link(link) = node {
        return link.title.clone();
    }
    node.children()?.iter().find_map(first_title)
}

/// The parse succeeds through both entry points, and the tree is returned for the checks.
fn parses(source: &str) -> Node {
    assert!(parse_mdx(source, whole(source)).is_ok(), "{source:?}");
    assert!(
        mdx_syntax_spans(source, whole(source)).is_ok(),
        "{source:?}"
    );
    to_mdast(source, &ParseOptions::mdx()).unwrap()
}

/// A space before a line ending in a link title (markdown-rs#207, with the inputs of
/// markdown-rs#207 and #211): `subtokenize.rs:149`, "expected link". The title keeps the
/// space, as the spec reads it.
#[rstest]
#[case::parenthesized("[](a (a \n))\n", "a \n")]
#[case::quoted("[x](/x \"> \n\")\n", "> \n")]
fn a_space_before_a_line_ending_in_a_title_is_kept(#[case] source: &str, #[case] title: &str) {
    assert_eq!(first_title(&parses(source)).as_deref(), Some(title));
}

/// markdown-rs#207 also changes a definition title, which never panicked: the space before a
/// line ending is kept, as in a link title. Its input is from the `tests/definition.rs` of that
/// PR.
#[test]
fn a_space_before_a_line_ending_in_a_definition_title_is_kept() {
    let tree = parses("[a]: b \"c \nd\"\n\n[a]");
    let Some(Node::Definition(definition)) = tree.children().unwrap().first() else {
        panic!("{tree:?}");
    };
    assert_eq!(definition.title.as_deref(), Some("c \nd"));
}

/// A space before a line ending in a reference label (markdown-rs#207, the input of
/// markdown-rs#209): `subtokenize.rs:149`, "expected link". The reference matches the
/// definition.
#[test]
fn a_space_before_a_line_ending_in_a_reference_label_matches_the_definition() {
    let tree = parses("[][a \n]\n\n[a ]:\0\n");
    let children = tree.children().unwrap();
    let Some(Node::LinkReference(reference)) = children[0].children().unwrap().first() else {
        panic!("{tree:?}");
    };
    let Node::Definition(definition) = &children[1] else {
        panic!("{tree:?}");
    };
    assert_eq!(reference.label.as_deref(), Some("a \n"));
    assert_eq!(reference.identifier, definition.identifier);
}
