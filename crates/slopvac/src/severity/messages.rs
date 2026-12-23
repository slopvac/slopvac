//! The messages of `rules` and `explain` severity resolution: a refused `--config`, a style that
//! does not ship, and the pieces of a refused config's description.

use slopvac_messages::{Catalog, Entry};

/// What severity resolution says when it cannot read the config.
#[derive(Debug, Catalog)]
pub(crate) enum SeverityMessage {
    /// `--config` names a file that does not exist.
    #[code("config-not-found")]
    #[message("--config {shown}: no such file")]
    ConfigNotFound {
        /// The path as given, relative to the working directory when it is absolute.
        shown: String,
    },
    /// `styles` lists a style that does not ship. The emitted code is `unknown-style`.
    #[code("cli-severity-unknown-style")]
    #[text("unknown style {name}; the styles that ship are: {shipped}.")]
    UnknownStyle {
        /// The listed name, debug-quoted.
        name: String,
        /// The names of the shipped styles, comma separated.
        shipped: String,
    },
    /// The start of every diagnostic of a refused config after the first.
    #[code("cli-severity-later-code")]
    #[text("error[{code}]:")]
    LaterCode {
        /// The stable code of the diagnostic.
        code: String,
    },
    /// The place a diagnostic points at, on its own line.
    #[code("cli-severity-location")]
    #[text("--> {file}:{line}:{column}")]
    Location {
        /// The config file as shown.
        file: String,
        /// The line of the diagnostic.
        #[count]
        line: usize,
        /// The column of the diagnostic.
        #[count]
        column: usize,
    },
    /// The place a diagnostic points at when no position in the file caused it: the file alone.
    #[code("cli-severity-location-file")]
    #[text("--> {file}")]
    LocationFile {
        /// The config file as shown.
        file: String,
    },
    /// The heading before a diagnostic's help text.
    #[code("cli-severity-help")]
    #[text("help:")]
    Help,
    /// Where a severity moved by the profile came from.
    #[code("cli-severity-shift-from")]
    #[text("profile severity_shift from {origin}")]
    ShiftFrom {
        /// The layer and location that set `severity_shift`.
        origin: String,
    },
}

/// Entries of [`SeverityMessage`], for the registry.
pub(crate) fn message_entries() -> &'static [Entry] {
    <SeverityMessage as Catalog>::entries()
}
