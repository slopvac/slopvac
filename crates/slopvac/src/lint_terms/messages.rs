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
    /// A terms file or blocklist cannot be read.
    #[code("terms-io")]
    #[message("{shown}: {what}: {detail}")]
    Unreadable {
        /// The path of the file, as shown under the project root.
        shown: String,
        /// What was being loaded, one of the `cli-terms-load-*` sentences.
        what: String,
        /// Why it failed, one of the other `cli-terms-*` sentences.
        detail: String,
    },
    /// A terms file or blocklist is over the size cap.
    #[code("terms-file-too-large")]
    #[message("{shown}: {what}: {detail}")]
    Oversized {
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
    /// The file has a key that is not known.
    #[code("cli-terms-unknown-key")]
    #[text("has an unknown key")]
    UnknownKey,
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
