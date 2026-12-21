//! The messages `slopvac-text` reports, as one catalog that the binary registers through
//! [`message_entries`].

use slopvac_messages::{Catalog, Entry};

/// The failures of pattern compiling and matching.
#[derive(Debug, Clone, PartialEq, Eq, Catalog)]
pub(crate) enum TextMessage {
    /// A pattern failed at match time, for example by reaching a PCRE2 limit.
    #[code("text-match-failed")]
    #[text("pattern match failed: {reason}")]
    MatchFailed { reason: String },
    /// A pattern did not compile.
    #[code("text-pattern-invalid")]
    #[text("pattern does not compile: {reason}")]
    PatternInvalid { reason: String },
}

/// The entries of the text catalog.
#[must_use]
pub fn message_entries() -> &'static [Entry] {
    TextMessage::entries()
}
