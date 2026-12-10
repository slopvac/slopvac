//! JSON Schema's `integer` takes a whole number written with a fraction, such as `1.0`, so
//! the readers of the model's integer fields take it too. They still refuse a fraction, a
//! negative number, a value outside the field's type or past 2^53 - 1, and zero where the
//! field is one-based.
#![allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![allow(missing_docs, reason = "an integration test crate has no public API")]

mod common;

use std::num::NonZeroUsize;

use common::{corpus, integers, load};
use rstest::rstest;
use serde::Deserialize;
use serde::de::value::{Error as ValueError, MapDeserializer};
use serde_json::json;
use slopvac_model::{
    ApiVersion, BudgetNoticeData, ConfigSource, DiagramUncheckedNoticeData, ItemLocation, LineCol,
    Report, SchemaVersion, SegmentRange, Span, UnknownRuleNoticeData,
};

#[test]
fn the_corpus_report_with_whole_numbers_written_as_floats_decodes() {
    let floats = load(&corpus().join("lint-report/valid/whole-numbers-with-a-fraction.json"));
    let ints = integers(&floats);
    assert_ne!(
        floats, ints,
        "the fixture must write its integers as floats"
    );
    let from_floats: Report = serde_json::from_value(floats).unwrap();
    let from_ints: Report = serde_json::from_value(ints.clone()).unwrap();
    // A notice keeps its `data` object as written, so compare with whole floats as integers.
    assert_eq!(
        integers(&serde_json::to_value(&from_floats).unwrap()),
        integers(&serde_json::to_value(&from_ints).unwrap())
    );
    assert_eq!(
        serde_json::to_value(&from_floats).unwrap()["summary"]["words"],
        json!(742)
    );
}

#[test]
fn the_common_corpus_values_written_as_floats_decode() {
    let valid = corpus().join("common/valid");
    let span: Span = serde_json::from_value(load(
        &valid.join("Span--whole-numbers-with-a-fraction.json"),
    ))
    .unwrap();
    assert_eq!((span.start(), span.end()), (3, 5));
    let at: LineCol = serde_json::from_value(load(
        &valid.join("LineCol--whole-numbers-with-a-fraction.json"),
    ))
    .unwrap();
    assert_eq!((at.line(), at.column()), (2, 1));
    let source: ConfigSource = serde_json::from_value(load(
        &valid.join("ConfigSource--whole-numbers-with-a-fraction.yaml"),
    ))
    .unwrap();
    assert_eq!(
        (
            source.line.map(NonZeroUsize::get),
            source.column.map(NonZeroUsize::get)
        ),
        (Some(2), Some(1))
    );
    let api: ApiVersion =
        serde_json::from_value(load(&valid.join("ApiVersion--one-with-a-fraction.json"))).unwrap();
    assert_eq!(api.get(), 1);
    assert!(
        serde_json::from_value::<SchemaVersion>(load(
            &valid.join("SchemaVersion--three-with-a-fraction.json")
        ))
        .is_ok()
    );
}

#[test]
fn each_notice_field_reads_a_whole_float() {
    let budget: BudgetNoticeData =
        serde_json::from_str(r#"{"budget": "fragments", "limit": 1000.0}"#).unwrap();
    assert_eq!(budget.limit, 1000);
    let diagram: DiagramUncheckedNoticeData =
        serde_json::from_str(r#"{"kind": "mermaid", "line": 1.0}"#).unwrap();
    assert_eq!(diagram.line.map(NonZeroUsize::get), Some(1));
    let unknown: UnknownRuleNoticeData =
        serde_json::from_str(r#"{"rule": "a.b", "line": 4.0, "column": 2.0}"#).unwrap();
    assert_eq!(
        (
            unknown.line.map(NonZeroUsize::get),
            unknown.column.map(NonZeroUsize::get)
        ),
        (Some(4), Some(2))
    );
    let item: ItemLocation = serde_json::from_str(r#"{"role": "changed", "line": 3.0}"#).unwrap();
    assert_eq!(item.line.get(), 3);
    let range: SegmentRange = serde_json::from_str(r#"{"start": 0.0, "end": 4.0}"#).unwrap();
    assert_eq!((range.start(), range.end()), (0, 4));
}

#[test]
fn an_optional_field_still_refuses_null() {
    assert!(
        serde_json::from_str::<DiagramUncheckedNoticeData>(r#"{"kind": "mermaid", "line": null}"#)
            .is_err()
    );
    let absent: DiagramUncheckedNoticeData =
        serde_json::from_str(r#"{"kind": "mermaid"}"#).unwrap();
    assert_eq!(absent.line, None);
}

#[test]
fn the_largest_exact_whole_float_reads_and_the_next_is_refused() {
    let largest: BudgetNoticeData =
        serde_json::from_str(r#"{"budget": "b", "limit": 9007199254740991.0}"#).unwrap();
    assert_eq!(largest.limit, 9_007_199_254_740_991);
    // 2^53: the float that 2^53 + 1 also rounds to, so the number it came from is unknown.
    assert!(
        serde_json::from_str::<BudgetNoticeData>(r#"{"budget": "b", "limit": 9007199254740992.0}"#)
            .is_err()
    );
    // An integer past 2^53 reads as before, since no float rounding touched it.
    let integer: BudgetNoticeData =
        serde_json::from_str(r#"{"budget": "b", "limit": 18446744073709551615}"#).unwrap();
    assert_eq!(integer.limit, u64::MAX);
}

#[test]
fn a_number_that_rounds_to_a_whole_float_reads_as_that_whole_number() {
    // The reader sees the number as an `f64`, so this reads as `3.0`, as a JSON Schema
    // validator sees it.
    assert_eq!(
        serde_json::from_str::<ApiVersion>("3.0000000000000001")
            .unwrap()
            .get(),
        3
    );
}

#[test]
fn a_whole_float_past_the_field_type_is_refused() {
    assert!(serde_json::from_str::<ApiVersion>("4294967296.0").is_err());
    assert_eq!(
        serde_json::from_str::<ApiVersion>("4294967295.0")
            .unwrap()
            .get(),
        u32::MAX
    );
}

#[rstest]
#[case::fraction("1.5")]
#[case::huge("1e300")]
#[case::past_u64("18446744073709551616.0")]
#[case::negative("-1.0")]
#[case::zero("0.0")]
#[case::negative_zero("-0.0")]
fn a_one_based_field_refuses_a_float_that_is_no_positive_integer(#[case] number: &str) {
    let source = format!(r#"{{"layer": "project", "line": {number}}}"#);
    assert!(
        serde_json::from_str::<ConfigSource>(&source).is_err(),
        "{number}"
    );
    let notice = format!(r#"{{"kind": "mermaid", "line": {number}}}"#);
    assert!(
        serde_json::from_str::<DiagramUncheckedNoticeData>(&notice).is_err(),
        "{number}"
    );
}

#[rstest]
#[case::fraction("2.5")]
#[case::huge("1e300")]
#[case::past_u64("18446744073709551616.0")]
#[case::negative("-1.0")]
fn a_count_refuses_a_float_that_is_no_whole_number(#[case] number: &str) {
    let budget = format!(r#"{{"budget": "b", "limit": {number}}}"#);
    assert!(
        serde_json::from_str::<BudgetNoticeData>(&budget).is_err(),
        "{number}"
    );
    let span = format!(r#"{{"start": {number}, "end": {number}}}"#);
    assert!(serde_json::from_str::<Span>(&span).is_err(), "{number}");
}

#[test]
fn a_count_reads_zero_written_as_a_float() {
    let span: Span = serde_json::from_str(r#"{"start": 0.0, "end": -0.0}"#).unwrap();
    assert_eq!((span.start(), span.end()), (0, 0));
}

#[rstest]
#[case::nan(f64::NAN)]
#[case::infinity(f64::INFINITY)]
#[case::negative_infinity(f64::NEG_INFINITY)]
fn a_float_that_is_no_number_is_refused(#[case] number: f64) {
    // JSON has no NaN or infinity, so the value comes from a format that can hold one.
    let fields =
        MapDeserializer::<_, ValueError>::new([("start", number), ("end", number)].into_iter());
    assert!(Span::deserialize(fields).is_err());
}

#[test]
fn an_integer_reads_as_before() {
    let budget: BudgetNoticeData = serde_json::from_str(r#"{"budget": "b", "limit": 7}"#).unwrap();
    assert_eq!(budget.limit, 7);
    let err = serde_json::from_str::<DiagramUncheckedNoticeData>(r#"{"kind": "m", "line": 0}"#)
        .unwrap_err()
        .to_string();
    assert!(err.contains("expected a nonzero usize"), "{err}");
    let err = serde_json::from_str::<DiagramUncheckedNoticeData>(r#"{"kind": "m", "line": "1"}"#)
        .unwrap_err()
        .to_string();
    assert!(err.contains("expected a nonzero usize"), "{err}");
}
