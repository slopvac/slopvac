//! The lines `slopvac reference` prints about the file it writes or checks, and its refusals.

use std::path::PathBuf;

use slopvac_messages::{Catalog, Entry};

/// What `slopvac reference` says about the `--write` file.
#[derive(Debug, Catalog)]
pub(crate) enum ReferenceText {
    /// `--check` found the file missing or different from the generated reference.
    #[code("reference-stale")]
    #[message(
        "{path} differs from the generated reference at line {line}. Run `slopvac reference --write {path}` to regenerate it."
    )]
    Stale {
        /// The file, as shown to the user.
        #[display_path]
        path: PathBuf,
        /// The first line that differs, counted from 1.
        #[count]
        line: usize,
    },
    /// `--check` found the file equal to the generated reference.
    #[code("cli-reference-current")]
    #[text("{path} is current")]
    Current {
        /// The file, as shown to the user.
        #[display_path]
        path: PathBuf,
    },
    /// `--write` wrote the file.
    #[code("cli-reference-wrote")]
    #[text("wrote {path} ({count} rules)")]
    Wrote {
        /// The file, as shown to the user.
        #[display_path]
        path: PathBuf,
        /// How many rules the document lists.
        #[count]
        count: usize,
    },
    /// `--check` was given without `--write`.
    #[code("cli-reference-check-needs-write")]
    #[text("--check needs --write to name the file to compare.")]
    CheckNeedsWrite,
    /// The file to check could not be read.
    #[code("cli-reference-read-failed")]
    #[text("{path}: cannot read: {reason}")]
    ReadFailed {
        /// The file, as shown to the user.
        #[display_path]
        path: PathBuf,
        /// Why, with no path in it.
        reason: String,
    },
    /// The `--write` path ends in `/`, `.` or `..`, so it names no file.
    #[code("cli-reference-write-needs-file-name")]
    #[text("--write needs a path that ends in a file name, not in `/`, `.` or `..`.")]
    WriteNeedsFileName,
    /// The file could not be written.
    #[code("cli-reference-write-failed")]
    #[text("{path}: cannot write: {reason}")]
    WriteFailed {
        /// The file, as shown to the user.
        #[display_path]
        path: PathBuf,
        /// Why, with no path in it.
        reason: String,
    },
}

/// Entries of the reference catalog, for the registry.
pub(crate) fn message_entries() -> &'static [Entry] {
    <ReferenceText as Catalog>::entries()
}

impl ReferenceText {
    /// The rendered text.
    pub(crate) fn text(&self) -> String {
        slopvac_messages::render(self)
    }
}
