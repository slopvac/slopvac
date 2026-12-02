//! Invariants over any input: the validator never panics, and the locator escape keeps its
//! length bound and always gives a valid report locator.

#![allow(
    clippy::panic,
    clippy::expect_used,
    reason = "test code: a panic is a failed test"
)]

use proptest::prelude::*;
use slopvac_extract::{
    ByteSpan, Extraction, Extractor, ReadOutcome, Reply, Segment, Unsupported, escape_locator,
    escaped_len, validate,
};
use slopvac_model::OriginLocator;

fn any_text() -> impl Strategy<Value = String> {
    prop_oneof![
        any::<String>(),
        "[a-z%\u{0}\u{85}\u{2028}\u{202A}\u{2066}é-]{0,12}",
    ]
}

fn any_segment() -> impl Strategy<Value = Segment> {
    (
        any_text(),
        any_text(),
        any::<u64>(),
        any::<u64>(),
        any_text(),
        any_text(),
        any_text(),
    )
        .prop_map(|(part, locator, start, end, text, context, role)| {
            Segment::new(
                part,
                locator,
                ByteSpan::new(start % 64, end % 64),
                text,
                context,
                role,
            )
        })
}

fn any_unsupported() -> impl Strategy<Value = Unsupported> {
    (
        any_text(),
        proptest::option::of(any_text()),
        proptest::option::of(any_text()),
    )
        .prop_map(|(part, locator, media_type)| {
            let mut entry = Unsupported::new(part);
            if let Some(l) = locator {
                entry = entry.with_locator(l);
            }
            if let Some(m) = media_type {
                entry = entry.with_media_type(m);
            }
            entry
        })
}

fn any_outcome() -> impl Strategy<Value = ReadOutcome> {
    prop_oneof![
        Just(ReadOutcome::Extracted),
        Just(ReadOutcome::Empty),
        Just(ReadOutcome::NoSource),
    ]
}

proptest! {
    #[test]
    fn the_validator_never_panics_and_ids_follow_reading_order(
        outcome in any_outcome(),
        segments in proptest::collection::vec(any_segment(), 0..6),
        unsupported in proptest::collection::vec(any_unsupported(), 0..3),
        byte_length in 0_u64..64,
    ) {
        let count = segments.len();
        let reply = Reply::Read(Extraction::new(outcome, segments, unsupported));
        if let Ok(slopvac_extract::Outcome::Read(validated)) =
            validate(byte_length, reply, Extractor::Plugin)
        {
            prop_assert_eq!(validated.segments().len(), count);
            for (i, segment) in validated.segments().iter().enumerate() {
                prop_assert_eq!(segment.id().as_str(), format!("s{}", i + 1));
                prop_assert!(segment.label().as_str().chars().count() <= 256);
            }
        }
    }

    #[test]
    fn an_escaped_locator_has_the_predicted_length_and_is_a_report_locator(
        locator in any_text().prop_filter("non-empty", |s| !s.is_empty()),
    ) {
        let escaped = escape_locator(&locator);
        prop_assert_eq!(escaped.chars().count(), escaped_len(&locator));
        prop_assert!(escaped_len(&locator) <= 12 * locator.chars().count());
        if escaped.chars().count() <= 3072 {
            prop_assert!(OriginLocator::new(escaped).is_ok());
        }
    }

    #[test]
    fn escaping_is_injective(a in any_text(), b in any_text()) {
        prop_assume!(a != b);
        prop_assert_ne!(escape_locator(&a), escape_locator(&b));
    }
}

#[test]
fn the_catalogs_register_distinct_kebab_codes() {
    let codes: Vec<_> = slopvac_extract::message_entries()
        .iter()
        .chain(slopvac_extract::phrase_entries())
        .map(|e| e.code)
        .collect();
    let mut unique = codes.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), codes.len());
    assert!(codes.iter().all(|c| c.starts_with("extract-")));
}
