//! The XML reader: ordinary parts parse into a tree, and each hostile part is refused with
//! its contract outcome (threat model C6 and TM-71).
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use std::fmt::Write as _;

use slopvac_office::{
    Budget, Check, Document, Element, Limits, Node, ReadError, XML_NAMESPACE, parse_xml,
};

fn budget(budget: Budget, limit: u64) -> ReadError {
    ReadError::Budget { budget, limit }
}

fn syntax() -> ReadError {
    ReadError::Malformed {
        check: Check::XmlSyntax,
    }
}

/// An element with `n` attributes.
fn attributes(n: usize) -> String {
    let mut out = String::from("<a");
    for i in 0..n {
        write!(out, " a{i}=\"\"").expect("write to a String");
    }
    out.push_str("/>");
    out
}

/// The child elements of `element`.
fn child_elements<'d>(element: &Element<'d>) -> Vec<Element<'d>> {
    element
        .children()
        .filter_map(|node| match node {
            Node::Element(child) => Some(child),
            _ => None,
        })
        .collect()
}

/// The text runs of `element` and its descendants, joined.
fn text_of(element: &Element<'_>) -> String {
    element
        .descendants()
        .filter_map(|node| match node {
            Node::Text(text) => Some(text.text()),
            _ => None,
        })
        .collect()
}

fn parse(text: &str) -> Document<'_> {
    parse_xml(text.as_bytes(), &Limits::default()).expect("parse")
}

#[test]
fn a_normal_part_parses() {
    let text = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="urn:w"><w:body><w:p w:id="1">Text &amp; more<![CDATA[ <raw> ]]></w:p></w:body></w:document>"#;
    let doc = parse(text);
    let root = doc.root();
    assert!(root.has_name(Some("urn:w"), "document"));
    let p = doc
        .nodes()
        .find_map(|node| match node {
            Node::Element(e) if e.has_name(Some("urn:w"), "p") => Some(e),
            _ => None,
        })
        .expect("paragraph");
    assert_eq!(p.attribute(Some("urn:w"), "id"), Some("1"));
    assert_eq!(p.attribute(None, "id"), None);
    assert_eq!(text_of(&p), "Text & more <raw> ");
}

#[test]
fn each_text_run_keeps_the_bytes_it_came_from() {
    let text = "<a>x &lt; y<![CDATA[<z>]]>&#65;</a>";
    let doc = parse(text);
    let runs: Vec<(String, &str)> = doc
        .nodes()
        .filter_map(|node| match node {
            Node::Text(run) => Some((run.text().to_owned(), &text[run.span()])),
            _ => None,
        })
        .collect();
    assert_eq!(
        runs,
        [
            ("x ".to_owned(), "x "),
            ("<".to_owned(), "&lt;"),
            (" y".to_owned(), " y"),
            ("<z>".to_owned(), "<z>"),
            ("A".to_owned(), "&#65;"),
        ]
    );
    assert_eq!(&text[doc.root().span()], "<a>");
}

#[test]
fn spans_count_a_byte_order_mark() {
    let text = "\u{FEFF}<a>hi</a>";
    let doc = parse(text);
    let span = doc
        .nodes()
        .find_map(|node| match node {
            Node::Text(run) => Some(run.span()),
            _ => None,
        })
        .expect("a text run");
    assert_eq!(&text[span], "hi");
    assert_eq!(&text[doc.root().span()], "<a>");
}

#[test]
fn children_skip_the_descendants_of_each_child() {
    let doc = parse("<r><a><x/><y/></a>t<b/></r>");
    let root = doc.root();
    let names: Vec<&str> = child_elements(&root)
        .iter()
        .map(Element::local_name)
        .collect();
    assert_eq!(names, ["a", "b"]);
    assert_eq!(root.children().count(), 3);
    assert_eq!(root.descendants().count(), 5);
}

#[test]
fn prefixes_resolve_to_their_innermost_declaration() {
    let text = r#"<r xmlns="urn:d" xmlns:p="urn:1"><p:a p:x="1"><b xmlns:p="urn:2" p:y="2"/></p:a><c xmlns=""/></r>"#;
    let doc = parse(text);
    let root = doc.root();
    assert_eq!(root.namespace(), Some("urn:d"));
    let children = child_elements(&root);
    assert_eq!(children.len(), 2);
    let (a, c) = (children[0], children[1]);
    assert!(a.has_name(Some("urn:1"), "a"));
    assert_eq!(a.attribute(Some("urn:1"), "x"), Some("1"));
    let grandchildren = child_elements(&a);
    assert_eq!(grandchildren.len(), 1);
    let b = grandchildren[0];
    assert!(b.has_name(Some("urn:d"), "b"));
    assert_eq!(b.attribute(Some("urn:2"), "y"), Some("2"));
    assert!(c.has_name(None, "c"));
    assert_eq!(
        root.attributes().count(),
        0,
        "declarations are not attributes"
    );
}

#[test]
fn the_xml_prefix_is_always_bound() {
    let doc = parse(r#"<t xml:space="preserve"> </t>"#);
    assert_eq!(
        doc.root().attribute(Some(XML_NAMESPACE), "space"),
        Some("preserve")
    );
    assert_eq!(text_of(&doc.root()), " ");
}

#[test]
fn attribute_values_are_unescaped_and_normalized() {
    let doc = parse("<a v=\"x &amp; y&#10;z\tw\"/>");
    assert_eq!(doc.root().attribute(None, "v"), Some("x & y\nz w"));
}

/// A DOCTYPE without an internal subset declares nothing, so the part reads as if it had
/// none: the text after it keeps the bytes it came from.
#[rstest::rstest]
#[case::bare("<!DOCTYPE a>")]
#[case::space_before_the_end("<!DOCTYPE a >")]
#[case::system(r#"<!DOCTYPE a SYSTEM "a.dtd">"#)]
#[case::system_in_single_quotes("<!DOCTYPE a SYSTEM 'a.dtd'>")]
#[case::public(r#"<!DOCTYPE a PUBLIC "-//A//DTD A 1.0//EN" "http://example.com/a.dtd">"#)]
#[case::brackets_in_a_literal(r#"<!DOCTYPE a SYSTEM "x[<!ENTITY y 'z'>]>.dtd">"#)]
#[case::line_ends("<!DOCTYPE\r\na\nSYSTEM\t'a.dtd'\n>")]
#[case::prefixed_name("<!DOCTYPE w:a>")]
#[case::after_a_comment("<!-- c --><!DOCTYPE a>")]
#[case::after_the_declaration(r#"<?xml version="1.0"?><!DOCTYPE a>"#)]
fn a_doctype_without_an_internal_subset_is_skipped(#[case] doctype: &str) {
    let text = format!("\u{FEFF}{doctype}\n<a>Text.</a>");
    let doc = parse(&text);
    assert!(doc.root().has_name(None, "a"));
    let runs: Vec<(&str, &str)> = doc
        .nodes()
        .filter_map(|node| match node {
            Node::Text(run) => Some((run.text(), &text[run.span()])),
            _ => None,
        })
        .collect();
    assert_eq!(runs, [("Text.", "Text.")]);
    assert_eq!(&text[doc.root().span()], "<a>");
}

/// A DOCTYPE with an internal subset, out of place, or with any token outside the XML 1.0
/// grammar is refused as a DTD.
#[rstest::rstest]
#[case::internal_subset(r#"<!DOCTYPE a [<!ENTITY x "xxxxxxxx">]><a>&x;</a>"#)]
#[case::empty_internal_subset("<!DOCTYPE a []><a/>")]
#[case::system_and_internal_subset(r#"<!DOCTYPE a SYSTEM "a.dtd" [<!ENTITY x "y">]><a/>"#)]
#[case::subset_after_a_bracket_in_a_literal(r#"<!DOCTYPE a SYSTEM "[" [<!ENTITY x "y">]><a/>"#)]
#[case::subset_after_a_close_in_a_literal(r#"<!DOCTYPE a SYSTEM "]>" [<!ENTITY x "y">]><a/>"#)]
#[case::lower_case("<!doctype a><a/>")]
#[case::mixed_case("<!DocType a><a/>")]
#[case::lower_case_system(r#"<!DOCTYPE a system "a.dtd"><a/>"#)]
#[case::no_name("<!DOCTYPE><a/>")]
#[case::no_space_after_the_keyword("<!DOCTYPEa><a/>")]
#[case::name_starts_with_a_digit("<!DOCTYPE 1a><a/>")]
#[case::system_without_a_literal("<!DOCTYPE a SYSTEM><a/>")]
#[case::system_without_a_space(r#"<!DOCTYPE a SYSTEM"a.dtd"><a/>"#)]
#[case::public_without_a_system_literal(r#"<!DOCTYPE a PUBLIC "-//A//EN"><a/>"#)]
#[case::bracket_in_a_public_id(r#"<!DOCTYPE a PUBLIC "[" "a.dtd"><a/>"#)]
#[case::unknown_keyword(r#"<!DOCTYPE a FILE "a.dtd"><a/>"#)]
#[case::literal_without_a_keyword(r#"<!DOCTYPE a "a.dtd"><a/>"#)]
#[case::control_character("<!DOCTYPE a SYSTEM \"\u{1}\"><a/>")]
#[case::two_doctypes("<!DOCTYPE a><!DOCTYPE a><a/>")]
#[case::after_the_root("<a/><!DOCTYPE a>")]
#[case::inside_the_root("<a><!DOCTYPE a></a>")]
#[case::before_the_declaration(r#"<!DOCTYPE a><?xml version="1.0"?><a/>"#)]
#[case::unclosed("<!DOCTYPE a [<!ENTITY x 'y'>")]
fn a_doctype_that_cannot_be_skipped_is_refused(#[case] text: &str) {
    let err = parse_xml(text.as_bytes(), &Limits::default()).expect_err("refuse");
    assert_eq!(
        err,
        ReadError::Malformed {
            check: Check::XmlDtd
        }
    );
    assert_eq!(err.check(), Some("xml-dtd"));
}

/// The external DTD a DOCTYPE names is never read, so an entity only it declares stays
/// undefined and its reference is refused.
#[test]
fn an_external_dtd_is_never_read() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let path = dir.path().join("a.dtd");
    std::fs::write(&path, r#"<!ENTITY x "Leaked.">"#).expect("write the DTD");
    let system = path.to_str().expect("a UTF-8 path");
    let results: Vec<_> = [system.to_owned(), format!("file://{system}")]
        .iter()
        .map(|id| {
            let text = format!(r#"<!DOCTYPE a SYSTEM "{id}"><a>&x;</a>"#);
            parse_xml(text.as_bytes(), &Limits::default()).map(|_| ())
        })
        .collect();
    assert_eq!(results, [Err(syntax()), Err(syntax())]);
}

/// The DOCTYPE counts toward the part size.
#[test]
fn a_doctype_counts_toward_the_byte_cap() {
    let text = format!(r#"<!DOCTYPE a SYSTEM "{}"><a/>"#, "x".repeat(100));
    let limits = Limits {
        xml_bytes: 100,
        ..Limits::default()
    };
    let err = parse_xml(text.as_bytes(), &limits).expect_err("refuse");
    assert_eq!(err, budget(Budget::XmlBytes, 100));
}

#[test]
fn an_element_at_the_attribute_cap_parses() {
    let part = attributes(1024);
    let doc = parse_xml(part.as_bytes(), &Limits::default()).expect("parse");
    assert_eq!(doc.root().attributes().count(), 1024);
}

#[test]
fn an_element_over_the_attribute_cap_is_refused() {
    let err = parse_xml(attributes(1025).as_bytes(), &Limits::default()).expect_err("refuse");
    assert_eq!(err, budget(Budget::XmlAttributes, 1024));
    assert_eq!(err.budget_name(), Some("xml-attributes"));
}

/// CDATA full of `=` and `<` does not count as attributes, but it counts toward the part
/// size.
#[test]
fn cdata_full_of_markup_characters_counts_only_as_bytes() {
    let part = format!("<a><![CDATA[{}]]></a>", "=<a b=\"c\" ".repeat(10_000));
    let few_attributes = Limits {
        xml_attributes: 1,
        xml_nodes: 2,
        ..Limits::default()
    };
    let doc = parse_xml(part.as_bytes(), &few_attributes).expect("parse");
    assert_eq!(doc.root().attributes().count(), 0);
    assert_eq!(doc.nodes().count(), 2);

    let small_parts = Limits {
        xml_bytes: 64 * 1024,
        ..few_attributes
    };
    let err = parse_xml(part.as_bytes(), &small_parts).expect_err("refuse");
    assert_eq!(err, budget(Budget::XmlBytes, 64 * 1024));
    assert_eq!(err.budget_name(), Some("xml-bytes"));
}

#[test]
fn deep_nesting_is_refused() {
    let part = format!("{}{}", "<a>".repeat(10_000), "</a>".repeat(10_000));
    let err = parse_xml(part.as_bytes(), &Limits::default()).expect_err("refuse");
    assert_eq!(err, budget(Budget::XmlDepth, 256));
    assert_eq!(err.budget_name(), Some("xml-depth"));
}

#[test]
fn nesting_at_the_depth_cap_parses() {
    let part = format!("{}{}", "<a>".repeat(256), "</a>".repeat(256));
    let empty_innermost = format!("{}<b/>{}", "<a>".repeat(255), "</a>".repeat(255));
    assert!(parse_xml(part.as_bytes(), &Limits::default()).is_ok());
    assert!(parse_xml(empty_innermost.as_bytes(), &Limits::default()).is_ok());
    let too_deep = format!("{}<b/>{}", "<a>".repeat(256), "</a>".repeat(256));
    assert_eq!(
        parse_xml(too_deep.as_bytes(), &Limits::default()).map(|_| ()),
        Err(budget(Budget::XmlDepth, 256))
    );
}

#[test]
fn a_namespace_flood_is_refused() {
    // One declaration per element keeps every element under the attribute cap.
    let mut part = String::from("<r>");
    for i in 0..1025 {
        write!(part, "<e xmlns:p{i}=\"urn:{i}\"/>").expect("write to a String");
    }
    part.push_str("</r>");
    let err = parse_xml(part.as_bytes(), &Limits::default()).expect_err("refuse");
    assert_eq!(err, budget(Budget::XmlNamespaces, 1024));
    assert_eq!(err.budget_name(), Some("xml-namespaces"));
}

#[test]
fn a_default_namespace_declaration_counts() {
    let part = r#"<r xmlns="urn:a"><e xmlns="urn:b"/></r>"#;
    let limits = Limits {
        xml_namespaces: 1,
        ..Limits::default()
    };
    assert_eq!(
        parse_xml(part.as_bytes(), &limits).map(|_| ()),
        Err(budget(Budget::XmlNamespaces, 1))
    );
}

#[test]
fn the_node_limit_is_reported_as_xml_nodes() {
    let part = format!("<r>{}</r>", "<e/>".repeat(100));
    let limits = Limits {
        xml_nodes: 50,
        ..Limits::default()
    };
    let err = parse_xml(part.as_bytes(), &limits).expect_err("refuse");
    assert_eq!(err, budget(Budget::XmlNodes, 50));
    assert_eq!(err.budget_name(), Some("xml-nodes"));
}

/// Attributes and text runs are stored too, so they count toward the node limit.
#[test]
fn attributes_and_text_count_as_nodes() {
    let limits = Limits {
        xml_nodes: 3,
        ..Limits::default()
    };
    assert!(parse_xml(br#"<a x="1">t</a>"#, &limits).is_ok());
    assert_eq!(
        parse_xml(br#"<a x="1" y="2">t</a>"#, &limits).map(|_| ()),
        Err(budget(Budget::XmlNodes, 3))
    );
    assert_eq!(
        parse_xml(br#"<a x="1">t<b/></a>"#, &limits).map(|_| ()),
        Err(budget(Budget::XmlNodes, 3))
    );
}

#[test]
fn a_part_over_the_byte_cap_is_refused_before_parsing() {
    let limits = Limits {
        xml_bytes: 3,
        ..Limits::default()
    };
    assert_eq!(
        parse_xml(b"<a/>", &limits).map(|_| ()),
        Err(budget(Budget::XmlBytes, 3))
    );
}

#[rstest::rstest]
#[case::same_name(br#"<a x="1" x="2"/>"#.as_slice())]
#[case::same_namespace(br#"<a xmlns:p="urn:a" xmlns:q="urn:a" p:x="1" q:x="2"/>"#.as_slice())]
#[case::same_declaration(br#"<a xmlns:p="urn:a" xmlns:p="urn:b"/>"#.as_slice())]
fn a_duplicate_attribute_is_refused(#[case] bytes: &[u8]) {
    assert_eq!(
        parse_xml(bytes, &Limits::default()).map(|_| ()),
        Err(syntax())
    );
}

#[test]
fn the_same_local_name_in_two_namespaces_is_two_attributes() {
    let doc = parse(r#"<a xmlns:p="urn:a" xmlns:q="urn:b" p:x="1" q:x="2" x="3"/>"#);
    let root = doc.root();
    assert_eq!(root.attribute(Some("urn:a"), "x"), Some("1"));
    assert_eq!(root.attribute(Some("urn:b"), "x"), Some("2"));
    assert_eq!(root.attribute(None, "x"), Some("3"));
}

#[rstest::rstest]
#[case::unclosed(b"<a><b></a>".as_slice())]
#[case::unclosed_root(b"<a><b/>".as_slice())]
#[case::not_utf8(b"<a>\xFF\xFE</a>".as_slice())]
#[case::empty(b"".as_slice())]
#[case::only_a_comment(b"<!-- c -->".as_slice())]
#[case::two_roots(b"<a/><b/>".as_slice())]
#[case::text_outside_the_root(b"<a/>tail".as_slice())]
#[case::reference_outside_the_root(b"&amp;<a/>".as_slice())]
#[case::undeclared_prefix(b"<p:a/>".as_slice())]
#[case::undeclared_attribute_prefix(b"<a p:x=\"1\"/>".as_slice())]
#[case::unknown_entity(b"<a>&nbsp;</a>".as_slice())]
#[case::unknown_entity_in_a_value(b"<a x=\"&nbsp;\"/>".as_slice())]
#[case::empty_prefixed_declaration(b"<a xmlns:p=\"\"/>".as_slice())]
#[case::xmlns_prefix(b"<xmlns:a/>".as_slice())]
#[case::late_declaration(b"<a/><?xml version=\"1.0\"?>".as_slice())]
#[case::two_colons(b"<a:b:c xmlns:a=\"urn:a\"/>".as_slice())]
fn a_part_that_does_not_parse_is_malformed(#[case] bytes: &[u8]) {
    let err = parse_xml(bytes, &Limits::default()).expect_err("refuse");
    assert_eq!(err, syntax());
    assert_eq!(err.check(), Some("xml-syntax"));
}

/// XML 1.0 `Char` excludes most C0 controls, the surrogates, and U+FFFE and U+FFFF, so a
/// character reference to one of them is not well formed, in text or in a value.
#[rstest::rstest]
#[case::nul("&#0;")]
#[case::control("&#1;")]
#[case::control_hex("&#x1F;")]
#[case::surrogate("&#xD800;")]
#[case::fffe("&#xFFFE;")]
#[case::ffff("&#65535;")]
fn a_reference_to_a_character_outside_xml_is_malformed(#[case] reference: &str) {
    for text in [
        format!("<a>{reference}</a>"),
        format!("<a x=\"{reference}\"/>"),
    ] {
        let err = parse_xml(text.as_bytes(), &Limits::default()).expect_err(&text);
        assert_eq!(err, syntax(), "{text}");
    }
}

#[rstest::rstest]
#[case::tab("&#9;", "\t")]
#[case::line_feed("&#xA;", "\n")]
#[case::carriage_return("&#13;", "\r")]
#[case::last_before_surrogates("&#xD7FF;", "\u{D7FF}")]
#[case::first_after_surrogates("&#xE000;", "\u{E000}")]
#[case::fffd("&#xFFFD;", "\u{FFFD}")]
#[case::astral("&#x10000;", "\u{10000}")]
#[case::last("&#x10FFFF;", "\u{10FFFF}")]
fn a_reference_to_an_xml_character_resolves(#[case] reference: &str, #[case] expected: &str) {
    let text = format!("<a>{reference}</a>");
    let doc = parse(&text);
    assert_eq!(text_of(&doc.root()), expected);
}

/// The namespace rules of XML namespaces 1.0: `xml` names only its own namespace, no other
/// prefix and not the default namespace may name it, `xmlns` and its namespace are never
/// declared, and one element declares a prefix once.
#[rstest::rstest]
#[case::xml_to_another_namespace(r#"<a xmlns:xml="urn:a"/>"#)]
#[case::another_prefix_to_xml(r#"<a xmlns:p="http://www.w3.org/XML/1998/namespace"/>"#)]
#[case::default_to_xml(r#"<a xmlns="http://www.w3.org/XML/1998/namespace"/>"#)]
#[case::xmlns_declared(r#"<a xmlns:xmlns="http://www.w3.org/2000/xmlns/"/>"#)]
#[case::prefix_to_xmlns(r#"<a xmlns:p="http://www.w3.org/2000/xmlns/"/>"#)]
#[case::default_to_xmlns(r#"<a xmlns="http://www.w3.org/2000/xmlns/"/>"#)]
#[case::xml_declared_twice(
    r#"<a xmlns:xml="http://www.w3.org/XML/1998/namespace" xmlns:xml="http://www.w3.org/XML/1998/namespace"/>"#
)]
#[case::default_declared_twice(r#"<a xmlns="urn:a" xmlns="urn:a"/>"#)]
fn a_declaration_that_breaks_the_namespace_rules_is_malformed(#[case] text: &str) {
    let err = parse_xml(text.as_bytes(), &Limits::default()).expect_err(text);
    assert_eq!(err, syntax());
}

#[test]
fn the_xml_prefix_may_be_declared_once_per_element() {
    let doc = parse(
        r#"<a xmlns:xml="http://www.w3.org/XML/1998/namespace"><b xmlns:xml="http://www.w3.org/XML/1998/namespace" xml:lang="en"/></a>"#,
    );
    let b = child_elements(&doc.root()).pop().expect("b");
    assert_eq!(b.attribute(Some(XML_NAMESPACE), "lang"), Some("en"));
}

#[test]
fn whitespace_comments_and_instructions_around_the_root_are_dropped() {
    let doc = parse("<?xml version=\"1.0\"?>\n<!-- c -->\n<a><?pi x?>b<!-- d --></a>\n");
    assert_eq!(doc.nodes().count(), 2);
    assert_eq!(text_of(&doc.root()), "b");
}
