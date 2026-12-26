//! The shapes of the `public-identifier` tagger: each finds its identifiers whole, and no shape
//! finds a tracker key or a document's own short id.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use rstest::rstest;
use slopvac_context::{
    BlockKind, OwnedBlock, PUBLIC_IDENTIFIER, PlainDocument, PublicIdentifierTagger, Tagger,
};

fn found(text: &str) -> Vec<(&str, &'static str)> {
    PublicIdentifierTagger::new()
        .unwrap()
        .find(text)
        .unwrap()
        .into_iter()
        .map(|(r, shape)| (&text[r], shape))
        .collect()
}

#[rstest]
#[case::rfc_space("see RFC 9110 for it", "RFC 9110", "body-prefix")]
#[case::rfc_hyphen("RFC-9110", "RFC-9110", "body-prefix")]
#[case::ecma("ECMA-262", "ECMA-262", "body-prefix")]
#[case::iso_slash("ISO/IEC 27001", "ISO/IEC 27001", "body-prefix")]
#[case::iso_part_year("ISO 8601-1:2019", "ISO 8601-1:2019", "body-prefix")]
#[case::pep("PEP 8", "PEP 8", "body-prefix")]
#[case::cwe("CWE-79", "CWE-79", "body-prefix")]
#[case::ms_bulletin("MS17-010", "MS17-010", "body-prefix")]
#[case::kb("KB5034441", "KB5034441", "body-prefix")]
#[case::nist_revision("SP 800-53r5", "SP 800-53r5", "body-prefix")]
#[case::mil_std("MIL-STD-810H", "MIL-STD-810H", "body-prefix")]
#[case::psr("PSR-12", "PSR-12", "body-prefix")]
#[case::cve("CVE-2024-3094", "CVE-2024-3094", "body-prefix")]
#[case::rustsec("RUSTSEC-2026-0649/0650", "RUSTSEC-2026-0649/0650", "multi-numeric")]
#[case::debian("DSA-5555-1", "DSA-5555-1", "multi-numeric")]
#[case::redhat("RHSA-2024:1234", "RHSA-2024:1234", "multi-numeric")]
#[case::ghsa("GHSA-jfh8-c2jp-5v3q", "GHSA-jfh8-c2jp-5v3q", "ghsa")]
#[case::owasp_top10("A01:2021", "A01:2021", "colon-year")]
#[case::three_gpp("TS 23.501", "TS 23.501", "dotted")]
#[case::itu("X.509", "X.509", "itu")]
#[case::itu_two_letters("BT.709", "BT.709", "itu")]
#[case::rtca("DO-178C", "DO-178C", "body-prefix")]
#[case::number_letter("ZX-178C", "ZX-178C", "number-letter")]
#[case::wg21("P2300R10", "P2300R10", "paper")]
#[case::attack("T1059.001", "T1059.001", "dotted")]
#[case::attack_tactic("TA0001", "TA0001", "attack")]
#[case::unicode("UAX #9", "UAX #9", "hash-body")]
#[case::unicode_hyphen("UAX-15", "UAX-15", "body-prefix")]
#[case::cert("VU#123456", "VU#123456", "hash-body")]
fn a_shape_finds_the_whole_identifier(
    #[case] text: &str,
    #[case] identifier: &str,
    #[case] shape: &str,
) {
    assert_eq!(found(text), [(identifier, shape)]);
}

#[rstest]
#[case::jira("PROJ-123")]
#[case::jira_long_prefix("PLAT-1042")]
#[case::branch("PROJ-123-add-login")]
#[case::github_key("GH-12")]
#[case::azure_boards("AB#123")]
#[case::pull_request("PR #482")]
#[case::issue("issue #596")]
#[case::threat_id("TM-12")]
#[case::finding_id("R0J-001")]
#[case::body_inside_a_word("XRFC-12")]
#[case::body_after_a_hyphen("NOT-RFC-12")]
#[case::no_digit("RFC and ISO")]
#[case::lower_case("rfc 9110 and pep 8")]
#[case::version("version 3.2 of Python 3.12")]
fn no_shape_finds_a_tracker_key_or_plain_text(#[case] text: &str) {
    assert_eq!(found(text), []);
}

#[test]
fn overlapping_shapes_merge_into_one_identifier() {
    // `body-prefix` and `colon-year` both read the edition; one range covers it.
    assert_eq!(
        found("ISO/IEC 27001:2022 and PLAT-1"),
        [("ISO/IEC 27001:2022", "body-prefix")]
    );
}

#[test]
fn each_tag_spans_the_identifier_in_the_source_and_skips_code_blocks() {
    let text = "The parser follows RFC 9110 and ECMA-262.";
    let code = "RFC 9110";
    let doc = PlainDocument {
        path: "a.md".into(),
        source_len: 200,
        blocks: vec![
            OwnedBlock {
                kind: BlockKind::Paragraph,
                span: 10..10 + text.len(),
                text: text.into(),
                heading_path: Vec::new(),
                heading_level: None,
                admonition_title: None,
            },
            OwnedBlock {
                kind: BlockKind::CodeBlock,
                span: 100..100 + code.len(),
                text: code.into(),
                heading_path: Vec::new(),
                heading_level: None,
                admonition_title: None,
            },
        ],
        ..PlainDocument::default()
    };
    let tags = PublicIdentifierTagger::new().unwrap().tag(&doc).unwrap();
    let spans: Vec<_> = tags
        .iter()
        .map(|t| (t.kind.as_str(), t.span.clone()))
        .collect();
    let at = |s: &str| {
        let start = 10 + text.find(s).unwrap();
        start..start + s.len()
    };
    assert_eq!(
        spans,
        [
            (PUBLIC_IDENTIFIER, at("RFC 9110")),
            (PUBLIC_IDENTIFIER, at("ECMA-262"))
        ]
    );
}
