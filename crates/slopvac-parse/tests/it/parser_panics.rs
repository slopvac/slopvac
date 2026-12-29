//! Inputs on which `markdown` 1.0.0 panicked, read through the public entry points. Each one
//! parses or returns an MDX syntax error; none is a contained parser failure
//! (`ParseError::Parser`), the error a panic becomes.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use markdown::mdast::{AttributeContent, AttributeValue, Node};
use markdown::{ParseOptions, to_mdast};
use rstest::rstest;
use slopvac_model::Span;
use slopvac_parse::{ParseError, mdx_syntax_spans, parse_mdx};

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
