//! The messages of the commands whose logic lives in an owner crate: the codes `terms` and
//! `genre` report, the output failure, and the sentences that `setup`, `prime`, `review` and
//! `claims` print for an `AgentsError`.
//!
//! The owner crates word their own errors. This module words the same errors again where the
//! CLI must show a path as policies section 1.7 says, so a path in an argument is already shown
//! root-relative, or as `<external>/<file name>`. A `{detail}` holds the owner's own text with
//! each path replaced by its shown form. Escaping for the terminal is `slopvac-8l4.21.27`.

use slopvac_messages::{Catalog, Entry};

/// The codes of `terms` and `genre`, the output failure and the steering sentences.
#[derive(Debug, Clone, PartialEq, Eq, Catalog)]
pub(crate) enum OwnersMessage {
    /// A terms file cannot be read.
    #[code("terms-io")]
    #[message("{detail}")]
    TermsIo {
        /// The owner's text, with its path shown.
        detail: String,
    },
    /// A terms file does not parse.
    #[code("terms-parse")]
    #[message("{detail}")]
    TermsParse {
        /// The owner's text, with its path shown.
        detail: String,
    },
    /// A terms file has no `schema_version`.
    #[code("terms-missing-schema-version")]
    #[message("{detail}")]
    TermsMissingSchemaVersion {
        /// The owner's text, with its path shown.
        detail: String,
    },
    /// A terms file declares a `schema_version` that is not supported.
    #[code("terms-schema-version")]
    #[message("{detail}")]
    TermsSchemaVersion {
        /// The owner's text, with its path shown.
        detail: String,
    },
    /// A terms file has a key that is not known.
    #[code("terms-unknown-key")]
    #[message("{detail}")]
    TermsUnknownKey {
        /// The owner's text, with its path shown.
        detail: String,
    },
    /// A changed terms file was not written, because another command holds its lock or it
    /// changed since it was read.
    #[code("terms-write-conflict")]
    #[message("{detail}")]
    TermsWriteConflict {
        /// The owner's text, with its path shown.
        detail: String,
    },
    /// A changed terms file was not written, because its path leads outside the root it is
    /// confined to.
    #[code("terms-write-unsafe")]
    #[message("{detail}")]
    TermsWriteUnsafe {
        /// The owner's text, with its path shown.
        detail: String,
    },
    /// An entry of a terms file is refused.
    #[code("terms-entry")]
    #[message("{detail}")]
    TermsEntry {
        /// The owner's text, with its path shown.
        detail: String,
    },
    /// `genre` failed for a reason other than a missing or oversized file.
    #[code("genre-failed")]
    #[message("{detail}")]
    GenreFailed {
        /// The owner's text, with each file argument shown.
        detail: String,
    },
    /// A `--assign` glob is not a valid pattern. The glob is a path the user typed, so only its
    /// position shows.
    #[code("genre-assign-glob-invalid")]
    #[text("--assign {position}: the glob is not a valid pattern")]
    AssignGlobInvalid {
        /// The one-based position of the `--assign` argument.
        position: usize,
    },
    /// The config of one input sets `mode = "code-comments"`, under which `lint` reads only the
    /// comments of a source file. `genre` classifies plain text, so it refuses that input.
    #[code("genre-code-comments-mode")]
    #[message(
        "{shown}: genre classifies prose only, and the config of this file sets mode = \"code-comments\""
    )]
    GenreCodeCommentsMode {
        /// The input as `lint` shows it.
        shown: String,
    },
    /// The output could not be written.
    #[code("cli-owners-output-failed")]
    #[text("cannot write output: {kind}")]
    OutputFailed {
        /// The kind of the I/O error, in the system's words.
        kind: String,
    },
    /// A steering target is not safe to write.
    #[code("cli-agents-unsafe-target")]
    #[text("unsafe steering target: {path}")]
    UnsafeTarget {
        /// The target, as shown.
        path: String,
    },
    /// The begin and end markers of the slopvac block do not pair.
    #[code("cli-agents-malformed-markers")]
    #[text("malformed or ambiguous slopvac markers in {path}; repair the begin/end pair first")]
    MalformedMarkers {
        /// The file, as shown.
        path: String,
    },
    /// An unclosed code fence hides the slopvac block.
    #[code("cli-agents-unclosed-fence")]
    #[text(
        "{path} has an unterminated code fence that would hide the slopvac block; close the fence first"
    )]
    UnclosedFence {
        /// The file, as shown.
        path: String,
    },
    /// A setup that failed after it changed some files.
    #[code("cli-agents-partial")]
    #[text("{message}; already changed: {changed}")]
    Partial {
        /// The sentence for the failure itself.
        message: String,
        /// The files that were changed before it, as shown, separated by `, `.
        changed: String,
    },
    /// The text could not be split into sentences.
    #[code("cli-agents-text-failed")]
    #[text("text segmentation failed: {detail}")]
    TextFailed {
        /// The text crate's own failure.
        detail: String,
    },
    /// An input is over a budget.
    #[code("cli-agents-input-budget")]
    #[text("{shown}: {detail}")]
    InputBudget {
        /// The input, escaped for the terminal.
        shown: String,
        /// The budget refusal's own text.
        detail: String,
    },
    /// A steering file is not UTF-8.
    #[code("cli-agents-not-utf8")]
    #[text("steering must be UTF-8: {path}")]
    NotUtf8 {
        /// The file, as shown.
        path: String,
    },
    /// A file changed while setup ran.
    #[code("cli-agents-conflict")]
    #[text("file changed during setup; retry: {path}")]
    Conflict {
        /// The file, as shown.
        path: String,
    },
    /// A file is not one that slopvac manages.
    #[code("cli-agents-not-managed")]
    #[text("{path} is not a slopvac-managed file; move it aside to install it")]
    NotManaged {
        /// The file, as shown.
        path: String,
    },
    /// A read or write failed.
    #[code("cli-agents-io")]
    #[text("{path}: {detail}")]
    Io {
        /// The file, as shown.
        path: String,
        /// The system's description of the failure.
        detail: String,
    },
}

/// Entries of `OwnersMessage`, for the registry.
#[must_use]
pub fn message_entries() -> &'static [Entry] {
    <OwnersMessage as Catalog>::entries()
}
