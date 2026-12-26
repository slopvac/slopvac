//! The detection probe: the `mimetype` and `[Content_Types].xml` markers of a package.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use crate::fixture;

use std::fmt::Write as _;

use fixture::{written, zero_bomb_beside};
use rstest::rstest;
use slopvac_office::{Check, Limits, ReadError, probe_markers};
use zip::CompressionMethod::{Deflated, Stored};

const DOCX_MAIN: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml";
const XLSX_MAIN: &str =
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml";

/// A `[Content_Types].xml` part with one `Override` per content type.
fn content_types(overrides: &[&str]) -> Vec<u8> {
    let mut part = String::from(
        r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/>"#,
    );
    for (i, content_type) in overrides.iter().enumerate() {
        write!(
            part,
            r#"<Override PartName="/part{i}.xml" ContentType="{content_type}"/>"#
        )
        .expect("write to a String");
    }
    part.push_str("</Types>");
    part.into_bytes()
}

#[test]
fn an_odf_package_gives_its_stored_mimetype() {
    let bytes = written(&[
        (
            "mimetype",
            b"application/vnd.oasis.opendocument.text",
            Stored,
        ),
        ("content.xml", b"<office:document-content/>", Deflated),
    ]);
    let markers = probe_markers(&bytes, &Limits::default()).expect("probe");
    assert_eq!(
        markers.mimetype(),
        Some("application/vnd.oasis.opendocument.text")
    );
    assert!(!markers.has_content_types());
    assert_eq!(markers.main_content_type(), None);
}

#[test]
fn an_epub_package_gives_its_stored_mimetype() {
    let bytes = written(&[
        ("mimetype", b"application/epub+zip", Stored),
        ("META-INF/container.xml", b"<container/>", Deflated),
    ]);
    let markers = probe_markers(&bytes, &Limits::default()).expect("probe");
    assert_eq!(markers.mimetype(), Some("application/epub+zip"));
    assert!(!markers.has_content_types());
}

#[test]
fn a_docx_package_gives_its_main_content_type() {
    let types = content_types(&[
        DOCX_MAIN,
        "application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml",
    ]);
    let bytes = written(&[
        ("[Content_Types].xml", &types, Deflated),
        ("word/document.xml", b"<w:document/>", Deflated),
    ]);
    let markers = probe_markers(&bytes, &Limits::default()).expect("probe");
    assert_eq!(markers.mimetype(), None);
    assert!(markers.has_content_types());
    assert_eq!(markers.main_content_type(), Some(DOCX_MAIN));
}

#[test]
fn a_package_with_neither_marker_gives_none() {
    let bytes = written(&[("readme.txt", b"plain", Deflated)]);
    let markers = probe_markers(&bytes, &Limits::default()).expect("probe");
    assert_eq!(markers.mimetype(), None);
    assert!(!markers.has_content_types());
    assert_eq!(markers.main_content_type(), None);
}

#[test]
fn a_deflated_mimetype_is_not_a_marker() {
    let bytes = written(&[("mimetype", b"application/epub+zip", Deflated)]);
    let markers = probe_markers(&bytes, &Limits::default()).expect("probe");
    assert_eq!(markers.mimetype(), None);
}

#[test]
fn a_mimetype_over_the_entry_cap_is_not_a_marker() {
    let bytes = written(&[("mimetype", b"application/epub+zip", Stored)]);
    let limits = Limits {
        entry_bytes: 8,
        ..Limits::default()
    };
    let markers = probe_markers(&bytes, &limits).expect("probe");
    assert_eq!(markers.mimetype(), None);
}

#[test]
fn a_mimetype_in_another_case_is_not_a_marker() {
    let bytes = written(&[("MIMETYPE", b"application/epub+zip", Stored)]);
    let markers = probe_markers(&bytes, &Limits::default()).expect("probe");
    assert_eq!(markers.mimetype(), None);
}

#[test]
fn an_epub_marker_is_kept_when_content_types_do_not_parse() {
    let bytes = written(&[
        ("mimetype", b"application/epub+zip", Stored),
        ("[Content_Types].xml", b"<Types", Stored),
    ]);
    let markers = probe_markers(&bytes, &Limits::default()).expect("probe");
    assert_eq!(markers.mimetype(), Some("application/epub+zip"));
    assert!(markers.has_content_types());
    assert_eq!(markers.main_content_type(), None);
}

#[test]
fn a_main_part_suffix_in_another_case_is_counted() {
    let mixed = "application/vnd.openxmlformats-officedocument.wordprocessingml.document.Main+XML";
    let types = content_types(&[mixed]);
    let bytes = written(&[("[Content_Types].xml", &types, Stored)]);
    let markers = probe_markers(&bytes, &Limits::default()).expect("probe");
    assert_eq!(markers.main_content_type(), Some(mixed));
}

#[test]
fn main_types_that_differ_only_in_case_are_one_type_in_its_first_spelling() {
    let mixed = "application/vnd.openxmlformats-officedocument.wordprocessingml.document.Main+XML";
    let types = content_types(&[DOCX_MAIN, mixed]);
    let bytes = written(&[("[Content_Types].xml", &types, Stored)]);
    let markers = probe_markers(&bytes, &Limits::default()).expect("probe");
    assert_eq!(markers.main_content_type(), Some(DOCX_MAIN));
}

#[test]
fn content_types_with_a_dtd_are_refused() {
    let part = br#"<?xml version="1.0"?><!DOCTYPE Types [<!ENTITY x "x">]><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>"#;
    let bytes = written(&[("[Content_Types].xml", part, Stored)]);
    let err = probe_markers(&bytes, &Limits::default()).expect_err("refuse");
    assert_eq!(
        err,
        ReadError::Malformed {
            check: Check::XmlDtd
        }
    );
    assert_eq!(err.check(), Some("xml-dtd"));
}

#[rstest]
#[case::none(&["application/xml"], None)]
#[case::one_repeated(&[DOCX_MAIN, DOCX_MAIN], Some(DOCX_MAIN))]
#[case::two_distinct(&[DOCX_MAIN, XLSX_MAIN], None)]
fn the_main_content_type_needs_exactly_one_distinct_value(
    #[case] overrides: &[&str],
    #[case] expected: Option<&str>,
) {
    let types = content_types(overrides);
    let bytes = written(&[("[Content_Types].xml", &types, Stored)]);
    let markers = probe_markers(&bytes, &Limits::default()).expect("probe");
    assert!(markers.has_content_types());
    assert_eq!(markers.main_content_type(), expected);
}

#[test]
fn an_override_outside_the_content_types_namespace_is_not_counted() {
    let part = format!(r#"<Types><Override PartName="/a.xml" ContentType="{DOCX_MAIN}"/></Types>"#);
    let bytes = written(&[("[Content_Types].xml", part.as_bytes(), Stored)]);
    let markers = probe_markers(&bytes, &Limits::default()).expect("probe");
    assert!(markers.has_content_types());
    assert_eq!(markers.main_content_type(), None);
}

/// The probe reads only its two entries. A deflate bomb beside them would trip the ratio
/// limit if it were inflated, so a clean probe shows it was not.
#[test]
fn the_probe_inflates_no_other_entry() {
    let types = content_types(&[DOCX_MAIN]);
    let bytes = zero_bomb_beside(
        "word/document.xml",
        8 << 20,
        &[
            (
                "mimetype",
                b"application/vnd.oasis.opendocument.text",
                Stored,
            ),
            ("[Content_Types].xml", &types, Deflated),
        ],
    );
    let markers = probe_markers(&bytes, &Limits::default()).expect("probe");
    assert_eq!(
        markers.mimetype(),
        Some("application/vnd.oasis.opendocument.text")
    );
    assert_eq!(markers.main_content_type(), Some(DOCX_MAIN));
}

#[test]
fn the_probe_applies_the_structural_checks_of_open() {
    let bytes = written(&[("../mimetype", b"application/epub+zip", Stored)]);
    assert_eq!(
        probe_markers(&bytes, &Limits::default()),
        Err(ReadError::Malformed {
            check: Check::UnsafePath
        })
    );
}
