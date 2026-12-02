//! The XML reader: ordinary parts parse, and each hostile part is refused with its contract
//! outcome before `roxmltree` builds a tree (threat model C6 and TM-71).
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use std::fmt::Write as _;

use slopvac_office::{Budget, Check, Limits, ReadError, parse_xml, prescan};

fn budget(budget: Budget, limit: u64) -> ReadError {
    ReadError::Budget { budget, limit }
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

#[test]
fn a_normal_part_parses() {
    let text = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="urn:w"><w:body><w:p w:id="1">Text &amp; more<![CDATA[ <raw> ]]></w:p></w:body></w:document>"#;
    let doc = parse_xml(text.as_bytes(), &Limits::default()).expect("parse");
    assert_eq!(doc.root_element().tag_name().name(), "document");
    let p = doc
        .descendants()
        .find(|n| n.has_tag_name(("urn:w", "p")))
        .expect("paragraph");
    assert_eq!(p.attribute(("urn:w", "id")), Some("1"));
    let text: String = p.children().filter_map(|n| n.text()).collect();
    assert_eq!(text, "Text & more <raw> ");
}

#[test]
fn a_doctype_is_refused() {
    let text = br#"<?xml version="1.0"?><!DOCTYPE a [<!ENTITY x "xxxxxxxx">]><a>&x;</a>"#;
    let err = parse_xml(text, &Limits::default()).expect_err("refuse");
    assert_eq!(
        err,
        ReadError::Malformed {
            check: Check::XmlDtd
        }
    );
    assert_eq!(err.check(), Some("xml-dtd"));
    assert_eq!(prescan(text, &Limits::default()), Err(err));
}

#[test]
fn an_element_at_the_attribute_cap_parses() {
    let limits = Limits::default();
    assert!(parse_xml(attributes(1024).as_bytes(), &limits).is_ok());
}

#[test]
fn an_element_over_the_attribute_cap_is_refused() {
    let err = prescan(attributes(1025).as_bytes(), &Limits::default()).expect_err("refuse");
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
        ..Limits::default()
    };
    let doc = parse_xml(part.as_bytes(), &few_attributes).expect("parse");
    assert_eq!(doc.root_element().attributes().len(), 0);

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
    let part = format!("{}{}", "<a>".repeat(255), "</a>".repeat(255));
    let empty_innermost = format!("{}<b/>{}", "<a>".repeat(255), "</a>".repeat(255));
    assert!(parse_xml(part.as_bytes(), &Limits::default()).is_ok());
    assert!(parse_xml(empty_innermost.as_bytes(), &Limits::default()).is_ok());
    let too_deep = format!("{}<b/>{}", "<a>".repeat(256), "</a>".repeat(256));
    assert_eq!(
        prescan(too_deep.as_bytes(), &Limits::default()),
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
        prescan(part.as_bytes(), &limits),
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

#[test]
fn a_part_over_the_byte_cap_is_refused_before_scanning() {
    let limits = Limits {
        xml_bytes: 3,
        ..Limits::default()
    };
    assert_eq!(prescan(b"<a/>", &limits), Err(budget(Budget::XmlBytes, 3)));
}

#[test]
fn a_duplicate_attribute_is_still_refused() {
    let err = parse_xml(br#"<a x="1" x="2"/>"#, &Limits::default()).expect_err("refuse");
    assert_eq!(
        err,
        ReadError::Malformed {
            check: Check::XmlSyntax
        }
    );
}

#[rstest::rstest]
#[case::unclosed(b"<a><b></a>".as_slice())]
#[case::not_utf8(b"<a>\xFF\xFE</a>".as_slice())]
#[case::empty(b"".as_slice())]
fn a_part_that_does_not_parse_is_malformed(#[case] bytes: &[u8]) {
    let err = parse_xml(bytes, &Limits::default()).expect_err("refuse");
    assert_eq!(
        err,
        ReadError::Malformed {
            check: Check::XmlSyntax
        }
    );
    assert_eq!(err.check(), Some("xml-syntax"));
}
