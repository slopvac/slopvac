//! The shared validator: the field rules of plugin-protocol.md section 5.5.3, the outcome
//! shapes of section 5.5.4 and the budgets of section 5.5.5.

#![allow(
    clippy::panic,
    clippy::expect_used,
    reason = "test code: a panic is a failed test"
)]

use rstest::rstest;
use slopvac_extract::{
    BudgetName, ByteSpan, DeclineReason, Disposition, Extraction, Extractor, Failure, FieldFault,
    InvalidReason, Outcome, ReadOutcome, Reply, Segment, Unsupported, Validated, ValidationError,
    validate,
};
use slopvac_model::{OriginKind, SegmentRange};

const FILE: u64 = 100;

fn seg(part: &str, locator: &str) -> Segment {
    Segment::new(
        part,
        locator,
        ByteSpan::new(0, 10),
        "Some text.",
        "prose",
        "body",
    )
}

fn read(outcome: ReadOutcome, segments: Vec<Segment>, unsupported: Vec<Unsupported>) -> Reply {
    Reply::Read(Extraction::new(outcome, segments, unsupported))
}

fn extracted(segments: Vec<Segment>) -> Reply {
    read(ReadOutcome::Extracted, segments, vec![])
}

fn run(reply: Reply) -> Result<Validated, ValidationError> {
    match validate(FILE, reply, Extractor::Plugin)? {
        Outcome::Read(validated) => Ok(validated),
        other => panic!("expected a read outcome, got {other:?}"),
    }
}

fn invalid(reply: Reply) -> InvalidReason {
    match run(reply) {
        Err(ValidationError::Invalid { reason, .. }) => reason,
        other => panic!("expected invalid output, got {other:?}"),
    }
}

fn budget(reply: Reply) -> (String, u64) {
    match run(reply) {
        Err(ValidationError::Budget { budget, limit }) => (budget.as_str().to_owned(), limit),
        other => panic!("expected a budget breach, got {other:?}"),
    }
}

fn segment_fault(segment: Segment) -> FieldFault {
    match invalid(extracted(vec![segment])) {
        InvalidReason::Segment { ordinal: 1, fault } => fault,
        other => panic!("expected a field fault, got {other:?}"),
    }
}

#[test]
fn a_locator_repeated_in_another_part_is_invalid() {
    let reason = invalid(extracted(vec![
        seg("word/header1.xml", "w:p[@w14:paraId=1A]"),
        seg("word/document.xml", "w:p[@w14:paraId=1A]"),
    ]));
    assert_eq!(
        reason,
        InvalidReason::DuplicateLocator {
            ordinal: 2,
            first: 1
        }
    );
}

#[test]
fn a_repeated_part_and_locator_is_invalid() {
    let reason = invalid(extracted(vec![
        seg("a.xml", "x"),
        seg("a.xml", "y"),
        seg("a.xml", "x"),
    ]));
    assert_eq!(
        reason,
        InvalidReason::DuplicateSegment {
            ordinal: 3,
            first: 1
        }
    );
}

#[test]
fn a_locator_repeated_in_one_part_after_a_different_part_reports_the_pair() {
    let reason = invalid(extracted(vec![seg("a.xml", "x"), seg("a.xml", "x")]));
    assert_eq!(
        reason,
        InvalidReason::DuplicateSegment {
            ordinal: 2,
            first: 1
        }
    );
}

#[rstest]
#[case::part_empty(seg("", "x"), FieldFault::PartEmpty)]
#[case::part_nul(seg("a\u{0}b", "x"), FieldFault::PartCharacter)]
#[case::part_c1(seg("a\u{85}", "x"), FieldFault::PartCharacter)]
#[case::part_del(seg("\u{7F}", "x"), FieldFault::PartCharacter)]
#[case::part_bidi(seg("a\u{202E}", "x"), FieldFault::PartCharacter)]
#[case::part_isolate(seg("a\u{2066}", "x"), FieldFault::PartCharacter)]
#[case::part_lrm(seg("a\u{200E}", "x"), FieldFault::PartCharacter)]
#[case::part_rlm(seg("a\u{200F}", "x"), FieldFault::PartCharacter)]
#[case::part_alm(seg("a\u{61C}", "x"), FieldFault::PartCharacter)]
#[case::locator_lrm(seg("a", "x\u{200E}"), FieldFault::LocatorCharacter)]
#[case::locator_rlm(seg("a", "x\u{200F}"), FieldFault::LocatorCharacter)]
#[case::locator_alm(seg("a", "x\u{61C}"), FieldFault::LocatorCharacter)]
#[case::locator_empty(seg("a", ""), FieldFault::LocatorEmpty)]
#[case::locator_tab(seg("a", "x\ty"), FieldFault::LocatorCharacter)]
#[case::locator_bidi(seg("a", "\u{2069}"), FieldFault::LocatorCharacter)]
#[case::span_reversed(
    Segment::new("a", "x", ByteSpan::new(5, 4), "t", "prose", "body"),
    FieldFault::SpanReversed
)]
#[case::span_past_file(
    Segment::new("a", "x", ByteSpan::new(0, FILE + 1), "t", "prose", "body"),
    FieldFault::SpanBeyondFile
)]
#[case::text_empty(
    Segment::new("a", "x", ByteSpan::new(0, 1), "", "prose", "body"),
    FieldFault::TextEmpty
)]
#[case::context_upper(
    Segment::new("a", "x", ByteSpan::new(0, 1), "t", "Prose", "body"),
    FieldFault::Context
)]
#[case::context_empty(
    Segment::new("a", "x", ByteSpan::new(0, 1), "t", "", "body"),
    FieldFault::Context
)]
#[case::role_digit_first(
    Segment::new("a", "x", ByteSpan::new(0, 1), "t", "prose", "1body"),
    FieldFault::Role
)]
#[case::role_space(
    Segment::new("a", "x", ByteSpan::new(0, 1), "t", "prose", "list item"),
    FieldFault::Role
)]
#[case::kind_unknown(seg("a", "x").with_kind("attribute"), FieldFault::Kind)]
#[case::kind_upper_case(seg("a", "x").with_kind("Element"), FieldFault::Kind)]
#[case::kind_empty(seg("a", "x").with_kind(""), FieldFault::Kind)]
fn a_segment_field_that_breaks_its_rule_is_invalid(
    #[case] segment: Segment,
    #[case] expected: FieldFault,
) {
    assert_eq!(segment_fault(segment), expected);
}

#[rstest]
#[case::empty_span_at_end(ByteSpan::new(FILE, FILE))]
#[case::whole_file(ByteSpan::new(0, FILE))]
fn a_span_up_to_the_file_length_is_valid(#[case] span: ByteSpan) {
    let segment = Segment::new("a", "x", span, "t", "prose", "body");
    assert!(run(extracted(vec![segment])).is_ok());
}

#[test]
fn an_unknown_role_is_kept() {
    let segment = Segment::new("a", "x", ByteSpan::new(0, 1), "t", "prose", "speaker-note");
    let validated = run(extracted(vec![segment])).expect("an unknown slug role is valid");
    assert_eq!(validated.segments()[0].role(), "speaker-note");
}

#[test]
fn two_segments_may_share_a_span() {
    let validated = run(extracted(vec![seg("a", "x"), seg("a", "y")])).expect("valid");
    assert_eq!(
        validated.segments()[0].span(),
        validated.segments()[1].span()
    );
}

#[rstest]
#[case::extracted_without_segments(
    read(ReadOutcome::Extracted, vec![], vec![]),
    InvalidReason::NoSegments
)]
#[case::empty_with_segments(
    read(ReadOutcome::Empty, vec![seg("a", "x")], vec![]),
    InvalidReason::SegmentsNotAllowed(ReadOutcome::Empty)
)]
#[case::no_source_with_segments(
    read(ReadOutcome::NoSource, vec![seg("a", "x")], vec![]),
    InvalidReason::SegmentsNotAllowed(ReadOutcome::NoSource)
)]
#[case::no_source_with_skipped_content(
    read(ReadOutcome::NoSource, vec![], vec![Unsupported::new("a")]),
    InvalidReason::UnsupportedNotAllowed
)]
fn a_result_whose_shape_breaks_its_outcome_is_invalid(
    #[case] reply: Reply,
    #[case] expected: InvalidReason,
) {
    assert_eq!(invalid(reply), expected);
}

#[rstest]
#[case::empty_part(Unsupported::new(""), FieldFault::PartEmpty)]
#[case::control_in_part(Unsupported::new("a\n"), FieldFault::PartCharacter)]
#[case::empty_locator(Unsupported::new("a").with_locator(""), FieldFault::LocatorEmpty)]
#[case::bidi_in_locator(
    Unsupported::new("a").with_locator("\u{202A}"),
    FieldFault::LocatorCharacter
)]
#[case::mark_in_locator(
    Unsupported::new("a").with_locator("x\u{200E}"),
    FieldFault::LocatorCharacter
)]
#[case::empty_media_type(Unsupported::new("a").with_media_type(""), FieldFault::MediaTypeEmpty)]
fn a_skipped_content_entry_that_breaks_a_field_rule_is_invalid(
    #[case] entry: Unsupported,
    #[case] expected: FieldFault,
) {
    let reason = invalid(read(ReadOutcome::Empty, vec![], vec![entry]));
    assert_eq!(
        reason,
        InvalidReason::Unsupported {
            ordinal: 1,
            fault: expected
        }
    );
}

#[test]
fn skipped_content_is_kept_next_to_an_empty_result_and_adds_an_info_notice() {
    let entry = Unsupported::new("word/embeddings/oleObject1.bin")
        .with_media_type("application/vnd.openxmlformats-officedocument.oleObject");
    let validated = run(read(ReadOutcome::Empty, vec![], vec![entry.clone()])).expect("valid");
    assert_eq!(validated.unsupported(), std::slice::from_ref(&entry));
    assert_eq!(
        entry.disposition(),
        Disposition::InfoNotice("extract-unsupported")
    );
}

fn chars(c: char, n: usize) -> String {
    std::iter::repeat_n(c, n).collect()
}

#[rstest]
#[case::role_at_cap(&chars('a', 64), None)]
#[case::role_over_cap(&chars('a', 65), Some(FieldFault::RoleLength))]
fn a_role_holds_at_most_64_characters(#[case] role: &str, #[case] fault: Option<FieldFault>) {
    let segment = Segment::new("a", "x", ByteSpan::new(0, 1), "t", "prose", role);
    match fault {
        None => assert!(run(extracted(vec![segment])).is_ok()),
        Some(expected) => assert_eq!(segment_fault(segment), expected),
    }
}

#[rstest]
#[case::media_type_at_cap(&chars('a', 1024), None)]
#[case::media_type_with_parameters("application/vnd.example+xml; charset=utf-8; version=2", None)]
#[case::media_type_over_cap(&chars('a', 1025), Some(FieldFault::MediaTypeLength))]
fn a_media_type_holds_at_most_1024_characters(
    #[case] media_type: &str,
    #[case] fault: Option<FieldFault>,
) {
    let entry = Unsupported::new("a").with_media_type(media_type);
    let reply = read(ReadOutcome::Empty, vec![], vec![entry]);
    match fault {
        None => assert!(run(reply).is_ok()),
        Some(expected) => assert_eq!(
            invalid(reply),
            InvalidReason::Unsupported {
                ordinal: 1,
                fault: expected
            }
        ),
    }
}

#[rstest]
#[case::part_at_cap(seg(&chars('é', 1024), "x"), None)]
#[case::part_over_cap(seg(&chars('é', 1025), "x"), Some(("part", 1024)))]
#[case::locator_at_cap(seg("a", &chars('é', 1024)), None)]
#[case::locator_over_cap(seg("a", &chars('é', 1025)), Some(("locator", 1024)))]
#[case::escaped_at_cap(seg("a", &chars('%', 1024)), None)]
#[case::escaped_over_cap(
    seg("a", &format!("{}\u{2028}a", chars('%', 1021))),
    Some(("locator", 3072))
)]
fn part_and_locator_budgets_count_code_points(
    #[case] segment: Segment,
    #[case] breach: Option<(&str, u64)>,
) {
    let reply = extracted(vec![segment]);
    match breach {
        None => assert!(run(reply).is_ok()),
        Some((name, limit)) => assert_eq!(budget(reply), (name.to_owned(), limit)),
    }
}

#[test]
fn a_budget_breach_wins_over_a_bad_character_in_the_same_part() {
    let part = format!("\u{0}{}", chars('a', 1024));
    assert_eq!(
        budget(extracted(vec![seg(&part, "x")])),
        ("part".to_owned(), 1024)
    );
}

#[rstest]
#[case::skipped_part_over_cap(Unsupported::new(chars('a', 1025)), ("part", 1024))]
#[case::skipped_locator_over_cap(
    Unsupported::new("a").with_locator(chars('a', 1025)),
    ("locator", 1024)
)]
#[case::skipped_locator_escaped_one_over_cap(
    Unsupported::new("a").with_locator(format!("{}\u{2028}a", chars('%', 1021))),
    ("locator", 3072)
)]
#[case::skipped_locator_of_line_separators(
    Unsupported::new("a").with_locator(chars('\u{2028}', 342)),
    ("locator", 3072)
)]
fn skipped_content_follows_the_name_budgets(
    #[case] entry: Unsupported,
    #[case] expected: (&str, u64),
) {
    let breach = budget(read(ReadOutcome::Empty, vec![], vec![entry]));
    assert_eq!(breach, (expected.0.to_owned(), expected.1));
}

#[test]
fn a_skipped_locator_that_escapes_to_the_cap_is_valid() {
    let entry = Unsupported::new("a").with_locator(chars('%', 1024));
    assert!(run(read(ReadOutcome::Empty, vec![], vec![entry])).is_ok());
}

#[test]
fn text_at_the_cap_is_valid_and_one_byte_more_breaches_it() {
    let half = 16_777_216;
    let with_text = |n: usize, locator: &str| {
        Segment::new(
            "a",
            locator,
            ByteSpan::new(0, 1),
            "x".repeat(n),
            "prose",
            "body",
        )
    };
    assert!(run(extracted(vec![with_text(half, "1"), with_text(half, "2")])).is_ok());
    assert_eq!(
        budget(extracted(vec![
            with_text(half, "1"),
            with_text(half + 1, "2")
        ])),
        ("text".to_owned(), 33_554_432)
    );
}

#[test]
fn nightly_skipped_entries_count_against_the_segment_budget() {
    let segments: Vec<_> = (0..999_999).map(|i| seg("a", &i.to_string())).collect();
    let at_cap = read(
        ReadOutcome::Extracted,
        segments.clone(),
        vec![Unsupported::new("b")],
    );
    assert!(run(at_cap).is_ok());
    let over = read(
        ReadOutcome::Extracted,
        segments,
        vec![Unsupported::new("b"), Unsupported::new("c")],
    );
    assert_eq!(budget(over), ("segments".to_owned(), 1_000_000));
}

#[rstest]
#[case::built_in(Extractor::BuiltIn, "extract-output-invalid")]
#[case::plugin(Extractor::Plugin, "plugin-output-invalid")]
fn invalid_output_takes_the_code_of_its_extractor(
    #[case] extractor: Extractor,
    #[case] code: &'static str,
) {
    let error = validate(FILE, extracted(vec![]), extractor).expect_err("no segments");
    assert_eq!(error.code(), code);
    assert_eq!(error.disposition(), Disposition::Incomplete(code));
}

#[test]
fn a_65_character_role_selects_the_role_length_fault_code() {
    let segment = Segment::new("a", "x", ByteSpan::new(0, 1), "t", "prose", chars('a', 65));
    assert_eq!(segment_fault(segment).code(), "extract-fault-role-length");
}

#[test]
fn a_1025_character_media_type_selects_the_media_type_length_fault_code() {
    let entry = Unsupported::new("a").with_media_type(chars('a', 1025));
    let fault = match invalid(read(ReadOutcome::Empty, vec![], vec![entry])) {
        InvalidReason::Unsupported { ordinal: 1, fault } => fault,
        other => panic!("expected a field fault, got {other:?}"),
    };
    assert_eq!(fault.code(), "extract-fault-media-type-length");
}

#[rstest]
#[case::role_built_in(Extractor::BuiltIn, "extract-output-invalid", true)]
#[case::role_plugin(Extractor::Plugin, "plugin-output-invalid", true)]
#[case::media_type_built_in(Extractor::BuiltIn, "extract-output-invalid", false)]
#[case::media_type_plugin(Extractor::Plugin, "plugin-output-invalid", false)]
fn an_over_long_role_or_media_type_is_output_invalid_with_its_fault_message(
    #[case] extractor: Extractor,
    #[case] code: &'static str,
    #[case] role: bool,
) {
    let reply = if role {
        let segment = Segment::new("a", "x", ByteSpan::new(0, 1), "t", "prose", chars('a', 65));
        extracted(vec![segment])
    } else {
        let entry = Unsupported::new("a").with_media_type(chars('a', 1025));
        read(ReadOutcome::Empty, vec![], vec![entry])
    };
    let error = validate(FILE, reply, extractor).expect_err("over the cap");
    assert_eq!(error.code(), code);
    assert_eq!(error.disposition(), Disposition::Incomplete(code));
    let expected = if role {
        "the role is longer than 64 characters"
    } else {
        "the media type is longer than 1024 characters"
    };
    assert!(error.to_string().contains(expected), "{error}");
}

#[rstest]
#[case::built_in(Extractor::BuiltIn)]
#[case::plugin(Extractor::Plugin)]
fn a_budget_breach_is_extract_budget_for_either_extractor(#[case] extractor: Extractor) {
    let reply = extracted(vec![seg(&chars('a', 1025), "x")]);
    let error = validate(FILE, reply, extractor).expect_err("over the part budget");
    assert_eq!(error.code(), "extract-budget");
}

#[rstest]
#[case::declined(Failure::Declined(DeclineReason::VariantUnsupported))]
#[case::encrypted(Failure::Encrypted)]
#[case::malformed(Failure::Malformed)]
#[case::budget_listed(Failure::Budget { budget: BudgetName::Segments, limit: 1_000_000 })]
#[case::budget_escaped_locator(Failure::Budget { budget: BudgetName::Locator, limit: 3072 })]
#[case::budget_unlisted(Failure::Budget { budget: BudgetName::parse("zip-entries"), limit: 7 })]
#[case::budget_unlisted_at_the_protocol_bound(Failure::Budget {
    budget: BudgetName::parse("zip-entries"),
    limit: 9_007_199_254_740_991,
})]
#[case::budget_unlisted_zero(Failure::Budget { budget: BudgetName::parse("zip-entries"), limit: 0 })]
fn a_failure_passes_through_unchanged(#[case] failure: Failure) {
    let outcome = validate(FILE, Reply::Failed(failure.clone()), Extractor::Plugin);
    assert_eq!(outcome, Ok(Outcome::Failed(failure)));
}

#[rstest]
#[case::one_over_the_bound(9_007_199_254_740_992)]
#[case::u64_max(u64::MAX)]
fn an_unlisted_budget_over_the_protocol_bound_is_invalid(#[case] limit: u64) {
    let budget = BudgetName::parse("zip-entries");
    let failure = Failure::Budget {
        budget: budget.clone(),
        limit,
    };
    let error = validate(FILE, Reply::Failed(failure), Extractor::Plugin).expect_err("bad limit");
    assert_eq!(
        error,
        ValidationError::Invalid {
            extractor: Extractor::Plugin,
            reason: InvalidReason::BudgetLimit { budget, limit }
        }
    );
}

#[test]
fn a_listed_budget_with_a_wrong_limit_is_invalid() {
    let failure = Failure::Budget {
        budget: BudgetName::Text,
        limit: 5,
    };
    let error = validate(FILE, Reply::Failed(failure), Extractor::Plugin).expect_err("bad limit");
    assert_eq!(
        error,
        ValidationError::Invalid {
            extractor: Extractor::Plugin,
            reason: InvalidReason::BudgetLimit {
                budget: BudgetName::Text,
                limit: 5
            }
        }
    );
}

#[test]
fn segment_ids_number_the_reading_order() {
    let validated =
        run(extracted(vec![seg("a", "z"), seg("a", "y"), seg("b", "x")])).expect("valid");
    let ids: Vec<_> = validated
        .segments()
        .iter()
        .map(|s| s.id().as_str())
        .collect();
    assert_eq!(ids, ["s1", "s2", "s3"]);
}

#[test]
fn the_origin_locator_is_the_escaped_locator_alone() {
    let validated = run(extracted(vec![seg("word/document.xml", "50%\u{2028}x")])).expect("valid");
    assert_eq!(
        validated.segments()[0].origin_locator().as_str(),
        "50%25%E2%80%A8x"
    );
}

#[test]
fn the_label_turns_line_separators_into_spaces() {
    let validated =
        run(extracted(vec![seg("a", "slide 3\u{2028}notes\u{2029}end")])).expect("valid");
    assert_eq!(
        validated.segments()[0].label().as_str(),
        "slide 3 notes end"
    );
}

#[test]
fn the_label_is_cut_to_256_code_points() {
    let locator = chars('é', 300);
    let validated = run(extracted(vec![seg("a", &locator)])).expect("valid");
    assert_eq!(validated.segments()[0].label().as_str(), chars('é', 256));
}

#[rstest]
#[case::whole_text(0, 10, true)]
#[case::empty_at_end(10, 10, true)]
#[case::past_text(0, 11, false)]
fn an_origin_exists_only_for_a_range_inside_the_text(
    #[case] start: usize,
    #[case] end: usize,
    #[case] exists: bool,
) {
    let validated = run(extracted(vec![seg("a", "x")])).expect("valid");
    let range = SegmentRange::new(start, end).expect("ordered");
    assert_eq!(validated.segments()[0].origin(range).is_some(), exists);
}

#[test]
fn an_origin_range_must_fall_on_character_boundaries() {
    let segment = Segment::new("a", "x", ByteSpan::new(0, 1), "é", "prose", "body");
    let validated = run(extracted(vec![segment])).expect("valid");
    let range = SegmentRange::new(0, 1).expect("ordered");
    assert!(validated.segments()[0].origin(range).is_none());
}

#[test]
fn an_origin_carries_the_segment_identity() {
    let validated = run(extracted(vec![seg("a", "Sheet1!B4")])).expect("valid");
    let origin = validated.segments()[0]
        .origin(SegmentRange::new(0, 4).expect("ordered"))
        .expect("inside the text");
    assert_eq!(origin.locator().as_str(), "Sheet1!B4");
    assert_eq!(origin.label().as_str(), "Sheet1!B4");
    assert_eq!(origin.segment().as_str(), "s1");
}

#[rstest]
#[case::element(Some("element"), Some(OriginKind::Element))]
#[case::resource(Some("resource"), Some(OriginKind::Resource))]
#[case::absent(None, None)]
fn an_origin_carries_the_segment_kind(
    #[case] sent: Option<&str>,
    #[case] expected: Option<OriginKind>,
) {
    let segment = seg("a", "x");
    let segment = match sent {
        Some(kind) => segment.with_kind(kind),
        None => segment,
    };
    let validated = run(extracted(vec![segment])).expect("valid");
    let origin = validated.segments()[0]
        .origin(SegmentRange::new(0, 4).expect("ordered"))
        .expect("inside the text");
    assert_eq!(origin.kind(), expected);
}

#[rstest]
#[case::unknown_format("unknown-format", Some(DeclineReason::UnknownFormat))]
#[case::variant("variant-unsupported", Some(DeclineReason::VariantUnsupported))]
#[case::outside_the_list("not-a-reason", None)]
fn decline_reasons_form_a_closed_list(#[case] wire: &str, #[case] expected: Option<DeclineReason>) {
    assert_eq!(DeclineReason::from_wire(wire), expected);
}

#[rstest]
#[case::extracted(ReadOutcome::Extracted, "docs/a.docx", Disposition::Complete)]
#[case::empty(ReadOutcome::Empty, "docs/a.docx", Disposition::Complete)]
#[case::no_source_plain(
    ReadOutcome::NoSource,
    "img/a.png",
    Disposition::InfoNotice("binary-no-source")
)]
#[case::no_source_promised(
    ReadOutcome::NoSource,
    "img/a.DRAWIO.PNG",
    Disposition::Incomplete("binary-no-source")
)]
fn a_read_outcome_gives_its_disposition(
    #[case] outcome: ReadOutcome,
    #[case] name: &str,
    #[case] expected: Disposition,
) {
    let segments = if outcome == ReadOutcome::Extracted {
        vec![seg("a", "x")]
    } else {
        vec![]
    };
    let validated =
        validate(FILE, read(outcome, segments, vec![]), Extractor::BuiltIn).expect("valid");
    assert_eq!(validated.disposition(name), expected);
}

#[test]
fn a_validation_message_names_positions_and_never_document_text() {
    let error = validate(
        FILE,
        extracted(vec![seg("a", "secret"), seg("b", "secret")]),
        Extractor::Plugin,
    )
    .expect_err("duplicate locator");
    let message = error.to_string();
    assert_eq!(
        message,
        "segment 2 has the same locator as segment 1 in another part"
    );
}

mod conformance {
    use super::*;

    /// The code points of the ranges `key` holds in the list that the Python SDK tests too.
    fn characters(key: &str) -> Vec<char> {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../schemas/v3/conformance/patterns/forbidden-characters.json"
        );
        let list: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).expect("list")).expect("json");
        let mut out = Vec::new();
        for range in list[key].as_array().expect("ranges") {
            let (lo, hi) = (
                range[0].as_u64().expect("lo"),
                range[1].as_u64().expect("hi"),
            );
            out.extend(
                (lo..=hi).map(|c| char::from_u32(u32::try_from(c).expect("u32")).expect("char")),
            );
        }
        out
    }

    #[test]
    fn the_part_and_locator_check_matches_the_shared_list() {
        for c in characters("forbidden") {
            let text = format!("a{c}b");
            assert_eq!(
                segment_fault(seg(&text, "x")),
                FieldFault::PartCharacter,
                "U+{:04X}",
                c as u32
            );
            assert_eq!(
                segment_fault(seg("a", &text)),
                FieldFault::LocatorCharacter,
                "U+{:04X}",
                c as u32
            );
        }
        for c in characters("allowed") {
            let text = format!("a{c}b");
            let ok = run(extracted(vec![seg(&text, &text)]));
            assert!(ok.is_ok(), "U+{:04X}", c as u32);
        }
    }
}
