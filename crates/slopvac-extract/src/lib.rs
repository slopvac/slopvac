//! The binary extraction contract that the native and plugin adapters share: format
//! detection, segment and outcome types, the budgets and one validator.
//!
//! The normative source is plugin-protocol.md section 5.5, with the origin rules of
//! lint-report.md (section Finding origin) and the budget names of the threat model.
//!
//! - [`resolve`] decides a file's [`Detection`] from its name and its [`Evidence`]: the
//!   [`Signature`] of its first bytes and, for a ZIP or PNG file, the markers that the
//!   caller read. It parses no container.
//! - A [`ZipProbe`] records whether the caller read the main part content type of
//!   `[Content_Types].xml` ([`MainContentType`]). Only a read type that matches the name's
//!   variant selects an Office Open XML format. An unfinished probe
//!   ([`MainContentType::Unread`]) does not claim the format: [`resolve`] treats it like a
//!   finished probe with no main type and gives [`Detection::Mismatch`]
//!   (`binary-format-mismatch`, exit 2).
//! - An extractor answers with a [`Reply`]. [`validate()`] checks it and returns an
//!   [`Outcome`], or a [`ValidationError`] whose code depends on the [`Extractor`]:
//!   `extract-output-invalid` for a built-in extractor, `plugin-output-invalid` for a plugin,
//!   and `extract-budget` for a breached budget.
//! - Each detection and outcome gives a [`Disposition`]: complete, an `info` notice that keeps
//!   exit 0, or an `unchecked` entry that makes the run exit 2.
//!
//! # Segment identity
//!
//! A validated segment gets the id `s<N>`, where `N` is its 1-based position in reading
//! order: `s1`, `s2` and so on. The order is deterministic for the same bytes, so the id is
//! stable, unique within the document and matches the report's segment id pattern. The
//! report's `origin.locator` is the escaped locator alone, so the validator also requires
//! each locator to be unique within the document. The label is the locator as received, with
//! U+2028 and U+2029 as spaces, cut to 256 code points. It is for display only and never
//! identifies a segment.

mod budget;
mod codes;
mod deadline;
mod detect;
mod format;
mod locator;
mod messages;
mod outcome;
mod segment;
mod validate;

pub use budget::{
    BudgetName, MAX_BUDGET_LIMIT, MAX_ESCAPED_LOCATOR_CHARS, MAX_IN_FLIGHT_BYTES,
    MAX_LOCATOR_CHARS, MAX_MEDIA_TYPE_CHARS, MAX_PART_CHARS, MAX_ROLE_CHARS, MAX_SEGMENTS,
    MAX_TEXT_BYTES, OtherBudget,
};
pub use deadline::{Clock, DEADLINE_BUDGET, Deadline, EXTRACT_DEADLINE, SystemClock};
pub use detect::{
    Detection, Evidence, MainContentType, NameClass, PngProbe, Signature, ZipProbe, classify_name,
    is_binary_name, name_promises_source, resolve,
};
pub use format::{BinaryFormat, Family, UnsupportedFormat};
pub use locator::{escape_locator, escaped_len};
pub use messages::{message_entries, phrase_entries};
pub use outcome::Disposition;
pub use segment::{
    ByteSpan, DeclineReason, Extraction, Extractor, Failure, ReadOutcome, Reply, Segment,
    Unsupported,
};
/// The kind an extractor names on a segment, re-exported so extractors need no model edge.
pub use slopvac_model::OriginKind;
pub use validate::{
    FieldFault, InvalidReason, KNOWN_ROLES, Outcome, Result, ValidSegment, Validated,
    ValidationError, validate,
};
