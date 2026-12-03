//! What a document adds to the lint report, and the exit class it implies
//! (plugin-protocol.md section 5.5.4, policies.md section 3.5).

/// The report effect of one document's detection or outcome.
///
/// A run exits 2 when any document is [`Disposition::Incomplete`]. Otherwise it exits 0, or
/// 1 when a finding fails a gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Disposition {
    /// The document was read in full and adds nothing.
    Complete,
    /// An `info` notice with this code in the root `notices`. The document stays complete.
    InfoNotice(&'static str),
    /// An entry with this code in the document's `unchecked` list. The run exits 2.
    Incomplete(&'static str),
}

impl Disposition {
    /// The exit code this document alone implies: 0, or 2 when it is incomplete.
    ///
    /// ```
    /// use slopvac_extract::Disposition;
    /// assert_eq!(Disposition::Complete.exit_code(), 0);
    /// assert_eq!(Disposition::Incomplete("extract-malformed").exit_code(), 2);
    /// ```
    #[must_use]
    pub const fn exit_code(self) -> u8 {
        match self {
            Self::Complete | Self::InfoNotice(_) => 0,
            Self::Incomplete(_) => 2,
        }
    }

    /// The code the report carries, if any.
    #[must_use]
    pub const fn code(self) -> Option<&'static str> {
        match self {
            Self::Complete => None,
            Self::InfoNotice(code) | Self::Incomplete(code) => Some(code),
        }
    }
}
