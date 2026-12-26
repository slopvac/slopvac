//! The messages `slopvac-context` reports, as one catalog that the binary registers through
//! [`message_entries`].
//!
//! [`ContextMessage`] holds the wording of each [`crate::Error`] variant. `Error` fills the
//! text parameters with escaped or raw values and renders the entry.

use std::sync::OnceLock;

use slopvac_messages::{Catalog, Entry};

/// The wording of each [`crate::Error`] variant.
#[derive(Debug, Clone, PartialEq, Eq, Catalog)]
pub(crate) enum ContextMessage {
    /// A regular expression failed to compile.
    #[code("context-pattern-invalid")]
    #[text("invalid pattern `{pattern}`: {reason}")]
    PatternInvalid { pattern: String, reason: String },
    /// A tagger pattern is longer than the pattern cap.
    #[code("tagger-pattern-too-long")]
    #[message("pattern is {len} bytes, over the {max}-byte limit")]
    PatternTooLong {
        #[count]
        len: usize,
        #[count]
        max: usize,
    },
    /// A pattern failed while matching, for example on a match or JIT stack limit.
    #[code("context-match-failed")]
    #[text("pattern `{pattern}` failed while matching: {reason}")]
    MatchFailed { pattern: String, reason: String },
    /// A tagger id was registered twice.
    #[code("context-tagger-duplicate")]
    #[text("tagger `{id}` is already registered")]
    TaggerDuplicate { id: String },
    /// The taggers produced more tags than the document is allowed.
    #[code("context-tag-limit")]
    #[text("the document has more than {limit} context tags")]
    TagLimit {
        #[count]
        limit: usize,
    },
    /// A text holds more sentences than its size allows.
    #[code("context-sentence-limit")]
    #[text("the text has more than {limit} sentences")]
    SentenceLimit {
        #[count]
        limit: usize,
    },
    /// A genre id that no definition provides.
    #[code("context-genre-unknown")]
    #[text("unknown genre `{id}`")]
    GenreUnknown { id: String },
    /// The genre that a document's front matter declares is one no definition provides. The
    /// value is document content and stays out of the text.
    #[code("context-declared-genre-unknown")]
    #[text("{path}: `genre` names no registered genre")]
    DeclaredGenreUnknown {
        #[display_path]
        path: String,
    },
    /// A YAML data file did not parse, or a value does not fit its field: a unit-enum field
    /// refuses any node but a plain, quoted or `!!str` name. The reason is the parser's own
    /// message, and the error carries the line of the value it refuses. Its column is the
    /// parser's: a place on that line, often its start, not the column of the value.
    #[code("context-yaml-invalid")]
    #[text("{reason}")]
    YamlInvalid { reason: String },
    /// A `files` pattern is not a valid gitignore-style glob.
    #[code("context-glob-invalid")]
    #[text("glob `{glob}`: {reason}")]
    GlobInvalid { glob: String, reason: String },
    /// A list of `files` patterns did not compile as a set. The reason is the parser's own
    /// message.
    #[code("context-glob-set-invalid")]
    #[text("{reason}")]
    GlobSetInvalid { reason: String },
    /// A `path` signal glob of a genre is invalid.
    #[code("context-signal-glob-invalid")]
    #[text("genre `{genre}`: glob `{glob}`: {reason}")]
    SignalGlobInvalid {
        genre: String,
        glob: String,
        reason: String,
    },
    /// A file could not be read.
    #[code("context-read-failed")]
    #[text("{path}: {reason}")]
    ReadFailed {
        #[display_path]
        path: String,
        reason: String,
    },
    /// A file is larger than the document size cap.
    #[code("context-file-too-large")]
    #[text("{path}: larger than the {cap}-byte document limit")]
    FileTooLarge {
        #[display_path]
        path: String,
        #[count]
        cap: u64,
    },
    /// A file was refused without a read.
    #[code("context-file-unreadable")]
    #[text("{path}: cannot read")]
    FileUnreadable {
        #[display_path]
        path: String,
    },
    /// A data file did not parse or validate. The reason is the validator's own message.
    #[code("context-data-invalid")]
    #[text("{reason}")]
    DataInvalid { reason: String },
    /// A pattern budget stopped a compile before it finished.
    #[code("context-pattern-budget-stopped")]
    #[text("a pattern budget stopped the compile")]
    PatternBudgetStopped,
    /// A `--assign` option has no `=`. The option's text is a path the user typed, so only its
    /// position shows.
    #[code("context-assign-missing-equals")]
    #[text("`--assign` {position} needs GLOB=GENRE")]
    AssignMissingEquals {
        /// The one-based position of the `--assign` argument.
        #[count]
        position: usize,
    },
}

/// The fixed help text of `slopvac genre`. Each reads as a `&'static str` for clap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Catalog)]
pub(crate) enum ContextPhrase {
    /// Help for the `FILE` operands of `genre`, which classifies plain text only.
    #[code("context-genre-files-help")]
    #[text(
        "Plain-text files and directories, selected as lint selects them in prose mode. A file that lint reads through an extractor, such as a DOCX or a mapped suffix, is refused with input-unsupported. A root config in code-comments mode is refused with genre-code-comments-mode"
    )]
    FilesHelp,
}

/// Why the genre schema could not be generated.
#[derive(Debug, Catalog)]
#[non_exhaustive]
pub enum GenreSchemaError {
    /// The config schema has no definition of this name, so the genre schema cannot take it.
    #[code("context-genre-schema-definition-missing")]
    #[message("config.schema.json defines no `{name}`, which the genre schema takes from it")]
    MissingConfigDefinition {
        /// The definition name.
        name: String,
    },
    /// The config schema is not a valid schema.
    #[code("context-genre-schema-invalid")]
    #[message("config.schema.json is not a valid schema")]
    InvalidConfigSchema {
        /// Why the conversion failed.
        #[source]
        source: serde_json::Error,
    },
    /// A definition that the genre schema takes from the config schema is not a valid schema.
    #[code("context-genre-schema-definition-invalid")]
    #[message("the `{name}` definition of config.schema.json is not a valid schema")]
    InvalidConfigDefinition {
        /// The definition name.
        name: String,
        /// Why the conversion failed.
        #[source]
        source: serde_json::Error,
    },
}

/// The entries of the context catalogs.
#[must_use]
pub fn message_entries() -> &'static [Entry] {
    static ENTRIES: OnceLock<Vec<Entry>> = OnceLock::new();
    ENTRIES.get_or_init(|| {
        [
            ContextMessage::entries(),
            ContextPhrase::entries(),
            GenreSchemaError::entries(),
        ]
        .concat()
    })
}
