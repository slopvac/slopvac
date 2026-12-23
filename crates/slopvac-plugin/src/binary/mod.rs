//! The binary extractor contract that both sides of the wire check (plugin-protocol.md
//! section 5.5): the closed list of format ids, the fixed budgets, the locator escaping of the
//! report, the reader of a result entry ([`decode_entry`]) and the rules every extractor's
//! output passes ([`check_extraction`]).
//!
//! The host's validator, `slopvac-extract`, runs [`check_extraction`] before it builds the
//! report forms of a segment, and the Rust SDK's driver runs it on a handler's outcome before
//! it sends it, so both refuse the same output for the same reason.

mod budget;
mod check;
mod format;
mod locator;
mod wire;

pub use budget::{
    BudgetName, MAX_BUDGET_LIMIT, MAX_ESCAPED_LOCATOR_CHARS, MAX_IN_FLIGHT_BYTES,
    MAX_LOCATOR_CHARS, MAX_MEDIA_TYPE_CHARS, MAX_PART_CHARS, MAX_ROLE_CHARS, MAX_SEGMENTS,
    MAX_TEXT_BYTES, OtherBudget,
};
pub use check::{
    ExtractionError, ExtractionInvalid, FieldFault, ORIGIN_KINDS, ReadOutcome, SegmentFields,
    UnsupportedFields, check_extraction,
};
pub use format::{BinaryFormat, Family, UnsupportedFormat};
pub use locator::{escape_locator, escaped_len};
pub use wire::{
    DeclineReason, EntryError, WireEntry, WireFailure, WireRead, WireSegment, WireUnsupported,
    decode_entry,
};
