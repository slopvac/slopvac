//! Error types.

use crate::{Format, Span};

/// The front-matter block does not parse.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid {format} front matter: {message}")]
#[non_exhaustive]
pub struct ParseError {
    /// The syntax that failed.
    pub format: Format,
    /// What the parser reported.
    pub message: String,
    /// Where it stopped, in whole-document coordinates, when the parser says.
    pub span: Option<Span>,
    parser_failure: bool,
}

/// The message of the error that a contained parser panic becomes.
const PARSER_FAILED: &str = "the parser failed on this input";

impl ParseError {
    /// An error for front matter that does not parse. [`is_parser_failure`](Self::is_parser_failure)
    /// is false.
    #[must_use]
    pub fn new(format: Format, message: impl Into<String>, span: Option<Span>) -> Self {
        Self {
            format,
            message: message.into(),
            span,
            parser_failure: false,
        }
    }

    /// The error for a panic that the crate contained in a third-party parser, with its fixed
    /// message. [`is_parser_failure`](Self::is_parser_failure) is true. Public so a host can
    /// test its handling of the failure; no parse error that a parser returns is this one.
    #[must_use]
    pub fn parser_failure(format: Format) -> Self {
        Self {
            format,
            message: PARSER_FAILED.to_owned(),
            span: None,
            parser_failure: true,
        }
    }

    /// Whether a third-party parser panicked on this input, as opposed to the input being
    /// malformed. The run cannot trust what it read from such a block.
    #[must_use]
    pub fn is_parser_failure(&self) -> bool {
        self.parser_failure
    }
}

/// A value does not fit the type being deserialised.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct DeError {
    /// What went wrong.
    pub message: String,
    /// The key or value at fault, in whole-document coordinates.
    pub span: Option<Span>,
}

impl serde::de::Error for DeError {
    fn custom<T: std::fmt::Display>(msg: T) -> Self {
        Self {
            message: msg.to_string(),
            span: None,
        }
    }
}

impl DeError {
    pub(crate) fn or_span(mut self, span: &Span) -> Self {
        if self.span.is_none() {
            self.span = Some(span.clone());
        }
        self
    }
}
