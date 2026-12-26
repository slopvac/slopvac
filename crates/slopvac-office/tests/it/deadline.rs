//! The cooperative deadline of the extractor (threat model C9, TM-74, the first-party half).
//!
//! The extractor checks its deadline before it reads each entry of a container, so it stops
//! between parts with the `deadline` budget. A test clock stands still for a set number of
//! readings and then jumps an hour ahead, so no test waits on wall-clock time.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use crate::fixture;

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use fixture::docx::{Docx, p};
use fixture::odf::{self, Odf};
use fixture::pptx::{Pptx, sp};
use fixture::xlsx::{Xlsx, inline, row};
use rstest::rstest;
use slopvac_extract::{
    BinaryFormat, BudgetName, Clock, Deadline, EXTRACT_DEADLINE, Extractor, Failure, Outcome,
    Reply, validate,
};
use slopvac_office::extract_until;

/// A clock that stands still for its first `still` readings, then jumps one hour ahead.
#[derive(Debug)]
struct Jumping {
    still: u32,
    reads: AtomicU32,
    base: OnceLock<Instant>,
}

impl Jumping {
    /// A clock for one test. It is leaked, because a deadline holds a `'static` clock.
    fn leak(still: u32) -> &'static Self {
        Box::leak(Box::new(Self {
            still,
            reads: AtomicU32::new(0),
            base: OnceLock::new(),
        }))
    }

    /// How often the clock was read.
    fn reads(&self) -> u32 {
        self.reads.load(Ordering::Relaxed)
    }
}

impl Clock for Jumping {
    fn now(&self) -> Instant {
        let base = *self.base.get_or_init(Instant::now);
        if self.reads.fetch_add(1, Ordering::Relaxed) < self.still {
            base
        } else {
            base + Duration::from_secs(3600)
        }
    }
}

/// A docx with eight header parts besides its body.
fn many_part_docx() -> Vec<u8> {
    (1..=8)
        .fold(Docx::new(&p("Body.")), |docx, n| {
            docx.part(
                "header",
                &format!("header{n}.xml"),
                "hdr",
                &p(&format!("Header {n}.")),
            )
        })
        .build()
}

/// An odt with a body and a styles part.
fn odt() -> Vec<u8> {
    Odf::text(&odf::p("Body.")).build()
}

/// A pptx with one slide.
fn pptx() -> Vec<u8> {
    Pptx::with_slide(&sp("5", "", &["Slide."])).build()
}

/// An xlsx with one inline-string cell.
fn xlsx() -> Vec<u8> {
    Xlsx::with_rows(&row(1, &inline("A1", "Cell."))).build()
}

/// An odp with one page.
fn odp() -> Vec<u8> {
    Odf::presentation(&format!(
        "<draw:page><draw:frame><draw:text-box>{}</draw:text-box></draw:frame></draw:page>",
        odf::p("Slide.")
    ))
    .build()
}

/// An ods with one cell.
fn ods() -> Vec<u8> {
    Odf::spreadsheet(&odf::sheet(&odf::row(&odf::cell("Cell.")))).build()
}

/// Extract `bytes` as `format` under a deadline on `clock`, and pass the reply through the
/// validator as the engine does.
fn run(format: BinaryFormat, bytes: &[u8], clock: &'static Jumping) -> Outcome {
    let reply = extract_until(format, bytes, Deadline::start(clock, EXTRACT_DEADLINE));
    validate(bytes.len() as u64, reply, Extractor::BuiltIn).expect("a valid reply")
}

/// The failure of a passed deadline: the `deadline` budget of 30 s.
fn passed() -> Failure {
    Failure::Budget {
        budget: BudgetName::parse("deadline"),
        limit: 30_000,
    }
}

/// A clock past the deadline stops the read at the next entry: the clock is read once to
/// start the deadline and once before each entry, and never again after the check that
/// found the deadline passed. `still` readings include the start, so `still - 1` entries
/// are read first.
#[rstest]
#[case::docx_before_the_first_part(BinaryFormat::Docx, many_part_docx(), 1)]
#[case::docx_between_parts(BinaryFormat::Docx, many_part_docx(), 6)]
#[case::odt_between_parts(BinaryFormat::Odt, odt(), 3)]
#[case::pptx_after_the_first_part(BinaryFormat::Pptx, pptx(), 2)]
#[case::xlsx_after_the_first_part(BinaryFormat::Xlsx, xlsx(), 2)]
#[case::odp_after_the_first_part(BinaryFormat::Odp, odp(), 2)]
#[case::ods_after_the_first_part(BinaryFormat::Ods, ods(), 2)]
fn a_passed_deadline_stops_the_read_between_parts(
    #[case] format: BinaryFormat,
    #[case] bytes: Vec<u8>,
    #[case] still: u32,
) {
    let clock = Jumping::leak(still);
    let outcome = run(format, &bytes, clock);
    assert_eq!(outcome, Outcome::Failed(passed()));
    assert_eq!(clock.reads(), still + 1);
}

/// A deadline that does not pass leaves the read whole: every part gives its text.
#[rstest]
#[case::docx(BinaryFormat::Docx, many_part_docx(), 9)]
#[case::odt(BinaryFormat::Odt, odt(), 1)]
#[case::pptx(BinaryFormat::Pptx, pptx(), 1)]
#[case::xlsx(BinaryFormat::Xlsx, xlsx(), 1)]
#[case::odp(BinaryFormat::Odp, odp(), 1)]
#[case::ods(BinaryFormat::Ods, ods(), 1)]
fn a_deadline_that_does_not_pass_leaves_the_read_whole(
    #[case] format: BinaryFormat,
    #[case] bytes: Vec<u8>,
    #[case] segments: usize,
) {
    let Outcome::Read(read) = run(format, &bytes, Jumping::leak(u32::MAX)) else {
        panic!("expected a read result");
    };
    assert_eq!(read.segments().len(), segments);
}

/// The same reply, without the validator: a passed deadline is a failure, never an empty
/// read.
#[test]
fn a_passed_deadline_is_a_failure_and_not_an_empty_read() {
    let clock = Jumping::leak(1);
    let reply = extract_until(
        BinaryFormat::Docx,
        &many_part_docx(),
        Deadline::start(clock, EXTRACT_DEADLINE),
    );
    assert_eq!(reply, Reply::Failed(passed()));
}
