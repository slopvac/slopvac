//! The messages `slopvac-parse` reports, as one catalog that the binary registers through
//! [`message_entries`].

use slopvac_messages::{Catalog, Entry};

/// Why a document did not parse.
#[derive(Debug, Clone, PartialEq, Eq, Catalog)]
pub(crate) enum ParseMessage {
    /// The body span does not fit the source. The text of the span error follows.
    #[code("parse-body-span-invalid")]
    #[text("invalid body span: {reason}")]
    BodySpan { reason: String },
    /// The MDX parser refused the body. The parser's message follows.
    #[code("parse-mdx-syntax")]
    #[text("MDX syntax error: {reason}")]
    MdxSyntax { reason: String },
    /// A third-party parser panicked on the document. The panic is contained.
    #[code("parse-parser-failed")]
    #[text("the parser failed on this input")]
    ParserFailed,
    /// The document needs more work than the parse budget allows.
    #[code("parse-budget-exceeded")]
    #[text("the document needs more work than the parse budget allows")]
    Budget,
    /// The segments of an HTML stream do not ascend, or they overlap.
    #[code("parse-segments-disordered")]
    #[text("the HTML segments must ascend and not overlap")]
    Segments,
    /// The document is longer than the parser accepts.
    #[code("parse-document-too-large")]
    #[text("the document is longer than the parser accepts")]
    TooLarge,
}

/// The entries of the parse catalog.
#[must_use]
pub fn message_entries() -> &'static [Entry] {
    ParseMessage::entries()
}
