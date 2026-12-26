//! `Finding.origin`: limits, range order, the origin/fix exclusion and the round trip.
#![allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::common;

use common::{corpus, load, published_lint_report};
use rstest::rstest;
use serde_json::{Value, json};
use slopvac_model::{
    Edit, Finding, FindingError, Fix, Origin, OriginKind, OriginLabel, OriginLocator, Report,
    SegmentId, SegmentRange, Span,
};

fn origin_json() -> Value {
    json!({
        "locator": "xl/worksheets/sheet1.xml#B4%25",
        "label": "Sheet1!B4",
        "segment": "s0004",
        "range": {"start": 6, "end": 11}
    })
}

fn finding_with_origin() -> Value {
    load(&corpus().join("lint-report/valid/finding-origin.json"))["documents"][0]["findings"][1]
        .clone()
}

#[test]
fn origin_round_trips_exactly() {
    let value = origin_json();
    let origin: Origin = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(origin.locator().as_str(), "xl/worksheets/sheet1.xml#B4%25");
    assert_eq!(origin.label().as_str(), "Sheet1!B4");
    assert_eq!(origin.segment().as_str(), "s0004");
    assert_eq!((origin.range().start(), origin.range().end()), (6, 11));
    assert_eq!(serde_json::to_value(&origin).unwrap(), value);
}

#[rstest]
#[case::resource("resource", OriginKind::Resource)]
#[case::element("element", OriginKind::Element)]
fn origin_with_a_kind_round_trips_exactly(#[case] wire: &str, #[case] kind: OriginKind) {
    let mut value = origin_json();
    value["kind"] = json!(wire);
    let origin: Origin = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(origin.kind(), Some(kind));
    assert_eq!(serde_json::to_value(&origin).unwrap(), value);
}

fn built_origin() -> Origin {
    Origin::new(
        OriginLocator::new("w:p[1]").unwrap(),
        OriginLabel::new("w:p[1]").unwrap(),
        SegmentId::new("s1").unwrap(),
        SegmentRange::new(0, 4).unwrap(),
    )
}

#[test]
fn an_origin_without_a_kind_writes_no_kind_key() {
    let value = serde_json::to_value(built_origin()).unwrap();
    assert_eq!(value.get("kind"), None, "{value}");
}

#[test]
fn an_origin_built_with_a_kind_writes_it() {
    let origin = built_origin().with_kind(OriginKind::Element);
    assert_eq!(serde_json::to_value(origin).unwrap()["kind"], "element");
}

#[rstest]
#[case::unknown_value(json!("attribute"))]
#[case::upper_case(json!("Element"))]
#[case::null(json!(null))]
#[case::not_a_string(json!(1))]
fn an_origin_kind_outside_the_closed_set_is_refused(#[case] kind: Value) {
    let mut value = origin_json();
    value["kind"] = kind;
    assert!(serde_json::from_value::<Origin>(value).is_err());
}

/// The report reader and the published schema judge an origin kind the same way.
#[rstest]
#[case::resource(json!("resource"), true)]
#[case::element(json!("element"), true)]
#[case::unknown_value(json!("attribute"), false)]
#[case::null(json!(null), false)]
#[case::number(json!(1), false)]
#[case::tagged_object(json!({"element": null}), false)]
fn an_origin_kind_is_accepted_or_refused_alike_by_the_reader_and_the_schema(
    #[case] kind: Value,
    #[case] accepted: bool,
) {
    let mut report = load(&corpus().join("lint-report/valid/finding-origin.json"));
    report["documents"][0]["findings"][1]["origin"]["kind"] = kind;
    assert_eq!(
        serde_json::from_value::<Report>(report.clone()).is_ok(),
        accepted,
        "reader"
    );
    assert_eq!(
        published_lint_report().is_valid(&report),
        accepted,
        "schema"
    );
}

#[test]
fn finding_keeps_its_origin_through_a_round_trip() {
    let value = finding_with_origin();
    assert_eq!(value["origin"]["segment"], "s0004");
    let finding: Finding = serde_json::from_value(value.clone()).unwrap();
    assert!(finding.origin().is_some());
    assert_eq!(serde_json::to_value(&finding).unwrap(), value);
}

/// Each field's limit: `n` code points pass, `n + 1` fail. ASCII and astral characters count
/// once each (U+1F600 is 4 UTF-8 bytes and 2 UTF-16 units).
#[rstest]
#[case::label_ascii_at_limit(|n| OriginLabel::new("a".repeat(n)).is_ok(), 256, true)]
#[case::label_ascii_over_limit(|n| OriginLabel::new("a".repeat(n)).is_ok(), 257, false)]
#[case::label_multibyte_at_limit(|n| OriginLabel::new("é".repeat(n)).is_ok(), 256, true)]
#[case::label_multibyte_over_limit(|n| OriginLabel::new("é".repeat(n)).is_ok(), 257, false)]
#[case::label_astral_at_limit(|n| OriginLabel::new("\u{1F600}".repeat(n)).is_ok(), 256, true)]
#[case::label_astral_over_limit(|n| OriginLabel::new("\u{1F600}".repeat(n)).is_ok(), 257, false)]
#[case::locator_ascii_at_limit(|n| OriginLocator::new("a".repeat(n)).is_ok(), 3072, true)]
#[case::locator_ascii_over_limit(|n| OriginLocator::new("a".repeat(n)).is_ok(), 3073, false)]
#[case::locator_cjk_at_limit(|n| OriginLocator::new("中".repeat(n)).is_ok(), 3072, true)]
#[case::locator_cjk_over_limit(|n| OriginLocator::new("中".repeat(n)).is_ok(), 3073, false)]
#[case::locator_astral_at_limit(|n| OriginLocator::new("\u{1F600}".repeat(n)).is_ok(), 3072, true)]
#[case::locator_astral_over_limit(|n| OriginLocator::new("\u{1F600}".repeat(n)).is_ok(), 3073, false)]
#[case::segment_id_at_limit(|n| SegmentId::new("a".repeat(n)).is_ok(), 64, true)]
#[case::segment_id_over_limit(|n| SegmentId::new("a".repeat(n)).is_ok(), 65, false)]
fn field_limit(#[case] accepts: fn(usize) -> bool, #[case] count: usize, #[case] expected: bool) {
    assert_eq!(accepts(count), expected);
}

/// An extractor locator of 1024 characters, each a `%` (one of the characters the report
/// escapes to three), becomes `%25` x 1024 = 3072 code points in the report. The report
/// accepts it and keeps it byte for byte. There is no Rust extractor yet, so this drives the
/// public `Finding` decode and encode with the escaped form.
#[test]
fn longest_extractor_locator_fits_the_report_origin_once_escaped() {
    let escaped = "%25".repeat(1024);
    assert_eq!(escaped.chars().count(), 3072);
    let mut value = finding_with_origin();
    value["origin"]["locator"] = json!(escaped);
    let finding: Finding = serde_json::from_value(value.clone()).unwrap();
    let origin = finding.origin().unwrap();
    assert_eq!(origin.locator().as_str(), escaped);
    assert_eq!(serde_json::to_value(&finding).unwrap(), value);
}

#[rstest]
#[case::lrm("a\u{200E}b")]
#[case::rlm("a\u{200F}b")]
#[case::alm("a\u{61C}b")]
fn a_bidirectional_mark_is_refused_in_a_locator_and_a_label(#[case] text: &str) {
    assert!(OriginLocator::new(text).is_err());
    assert!(OriginLabel::new(text).is_err());
}

#[test]
fn reversed_range_is_rejected_by_constructor_and_decode() {
    assert!(SegmentRange::new(5, 4).is_err());
    assert!(SegmentRange::new(4, 4).is_ok());
    let mut value = origin_json();
    value["range"] = json!({"start": 11, "end": 6});
    assert!(serde_json::from_value::<Origin>(value).is_err());
}

#[test]
fn origin_with_fix_is_rejected_at_decode_and_by_the_builder() {
    let mut value = finding_with_origin();
    value["fix"] = json!({"edits": [{"span": {"start": 0, "end": 1}, "text": "x"}]});
    let err = serde_json::from_value::<Finding>(value.clone()).unwrap_err();
    assert!(
        err.to_string().contains("origin cannot carry a fix"),
        "{err}"
    );

    let finding: Finding = serde_json::from_value(finding_with_origin()).unwrap();
    let fix = Fix::new(vec![Edit {
        span: Span::new(0, 1).unwrap(),
        text: "x".into(),
    }])
    .unwrap();
    assert_eq!(
        finding.with_fix(Some(fix)),
        Err(FindingError::OriginWithFix)
    );
}

#[rstest]
#[case::partial_extent("end_line")]
#[case::zero_position("line")]
fn origin_with_fix_wins_over_other_wire_failures(#[case] broken: &str) {
    let mut value = finding_with_origin();
    value["fix"] = json!({"edits": [{"span": {"start": 0, "end": 1}, "text": "x"}]});
    let object = value.as_object_mut().unwrap();
    if broken == "line" {
        object.insert("line".into(), json!(0));
    } else {
        object.remove(broken);
    }
    let err = serde_json::from_value::<Finding>(value).unwrap_err();
    assert!(
        err.to_string().contains("origin cannot carry a fix"),
        "{err}"
    );
}

mod conformance {
    use super::*;

    /// The code points of the ranges `key` holds in the list that the Python SDK tests too.
    fn characters(key: &str) -> Vec<char> {
        let list: Value = serde_json::from_str(
            &std::fs::read_to_string(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../schemas/v3/conformance/patterns/forbidden-characters.json"
            ))
            .unwrap(),
        )
        .unwrap();
        let mut out = Vec::new();
        for range in list[key].as_array().unwrap() {
            let (lo, hi) = (range[0].as_u64().unwrap(), range[1].as_u64().unwrap());
            out.extend((lo..=hi).map(|c| char::from_u32(u32::try_from(c).unwrap()).unwrap()));
        }
        out
    }

    #[test]
    fn the_origin_character_check_matches_the_shared_list() {
        for c in characters("forbidden")
            .into_iter()
            .chain(characters("origin_only"))
        {
            let text = format!("a{c}b");
            assert!(OriginLocator::new(&text).is_err(), "U+{:04X}", c as u32);
            assert!(OriginLabel::new(&text).is_err(), "U+{:04X}", c as u32);
        }
        for c in characters("allowed") {
            let text = format!("a{c}b");
            assert!(OriginLabel::new(&text).is_ok(), "U+{:04X}", c as u32);
        }
    }
}
