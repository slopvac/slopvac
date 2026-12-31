//! The messages of the term inputs: why a terms file or blocklist is refused, and why the
//! engine behind them is not available.

use slopvac_messages::{Catalog, Entry};

/// A refusal of the term inputs. None of its parameters holds a word, term or key from a file.
#[derive(Debug, Catalog)]
pub(crate) enum TermsMessage {
    /// A terms file or blocklist is refused.
    #[code("terms-invalid")]
    #[message("{shown}: {what}: {detail}")]
    Invalid {
        /// The path of the file, as shown under the project root.
        shown: String,
        /// What was being loaded, one of the `cli-terms-load-*` sentences.
        what: String,
        /// Why it failed, one of the other `cli-terms-*` sentences.
        detail: String,
    },
    /// The engine cannot be built.
    #[code("engine-unavailable")]
    #[message("{detail}")]
    EngineUnavailable {
        /// The engine's own text, or one of the `cli-terms-*` sentences.
        detail: String,
    },
    /// What was being loaded: a terms file.
    #[code("cli-terms-load-terms-file")]
    #[text("cannot load the terms file")]
    LoadTermsFile,
    /// What was being loaded: a blocklist.
    #[code("cli-terms-load-blocklist")]
    #[text("cannot load the blocklist")]
    LoadBlocklist,
    /// The file cannot be read.
    #[code("cli-terms-not-readable")]
    #[text("cannot be read")]
    NotReadable,
    /// The file is over the size cap.
    #[code("cli-terms-too-large")]
    #[text("is larger than {cap} bytes")]
    TooLarge {
        /// The cap in bytes.
        #[count]
        cap: u64,
    },
    /// The file does not parse.
    #[code("cli-terms-malformed")]
    #[text("is malformed")]
    Malformed,
    /// The file does not parse at a place the parser names.
    #[code("cli-terms-malformed-at")]
    #[text("is malformed at line {line}, column {column}")]
    MalformedAt {
        /// The one-based line.
        #[count]
        line: usize,
        /// The one-based column.
        #[count]
        column: usize,
    },
    /// The file has no `schema_version`.
    #[code("cli-terms-no-schema-version")]
    #[text("has no `schema_version`; set `schema_version = {version}`")]
    NoSchemaVersion {
        /// The schema version the file must declare.
        version: String,
    },
    /// The file declares a `schema_version` that is not supported.
    #[code("cli-terms-schema-version-unsupported")]
    #[text("has an unsupported `schema_version`; set `schema_version = {version}`")]
    SchemaVersionUnsupported {
        /// The schema version the file must declare.
        version: String,
    },
    /// The file declares a `schema_version` newer than this build reads.
    #[code("cli-terms-schema-version-newer")]
    #[text(
        "has a `schema_version` that is newer than this slopvac reads (this build reads version {supported}); {help}"
    )]
    SchemaVersionNewer {
        /// The version this build reads.
        supported: String,
        /// How to upgrade slopvac.
        help: String,
    },
    /// The file has a key that is not known.
    #[code("cli-terms-unknown-key")]
    #[text("has an unknown key")]
    UnknownKey,
    /// An entry of the file has a key that is not known. The key is file text, so only the
    /// entry is named.
    #[code("cli-terms-unknown-key-in")]
    #[text("has an unknown key in {entry}")]
    UnknownKeyIn {
        /// The entry, such as `terms[3]`.
        entry: String,
    },
    /// An entry, counted from one, is not valid.
    #[code("cli-terms-entry-numbered")]
    #[text("entry {number} {problem}")]
    EntryNumbered {
        /// The entry number.
        #[count]
        number: usize,
        /// The fixed phrase for the problem.
        problem: String,
    },
    /// An entry with no number is not valid.
    #[code("cli-terms-entry-unnumbered")]
    #[text("has an entry that {problem}")]
    EntryUnnumbered {
        /// The fixed phrase for the problem.
        problem: String,
    },
    /// A blocklist entry does not compile. The engine's own text can quote a word, so it is not
    /// forwarded.
    #[code("cli-terms-blocklist-uncompilable")]
    #[text("a blocklist entry cannot be compiled")]
    BlocklistUncompilable,
}

/// Entries of [`TermsMessage`], for the registry.
pub(crate) fn message_entries() -> &'static [Entry] {
    <TermsMessage as Catalog>::entries()
}
