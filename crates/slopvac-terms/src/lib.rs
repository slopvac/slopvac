//! Project terms: term files, word blocklists, allow lists and the casing check.
//!
//! A term is a product name, language, protocol or acronym with a canonical
//! spelling. [`TermSet::check_casing`] flags case-insensitive matches that
//! differ from the canonical spelling and from every declared variant.
//! Plurals and possessives need no declaration. [`TermSet::exempt_spans`] gives the
//! occurrences that exempt their span from lexical rules. Blocklists use `[[entries]]`
//! tables of word, part of speech and reason, under `schema_version = 3`. A terms file may
//! also hold `[[patterns]]`, PCRE2 patterns whose matches exempt their span as a term does.
//! [`propernoun`] infers candidate names from body prose, for `terms suggest`
//! and heading checks.

mod blocklist;
mod casing;
pub mod cli;
mod edit;
mod error;
pub mod import;
mod messages;
pub mod propernoun;
mod read;
mod reference;
mod shape;
pub mod suggest;
mod wire;

pub use blocklist::{BLOCKLIST_SCHEMA_VERSION, Blocklist, BlocklistEntry, Pos};
pub use casing::{CasingFinding, TermSet, exempts_spans};
pub use edit::{Ambient, Save, TermsDoc, infer_ignore_case};
pub use error::{EntryProblem, ParseProblem, TermsError, WriteProblem};
pub use messages::{
    file_too_large_code, inputs_too_large_code, message_entries, phrase_entries, text_entries,
};
pub use read::MAX_TERMS_FILE_BYTES;
pub use reference::reference_pages;
pub use shape::{MAX_TERM_PATTERNS, TERMS_SCHEMA_VERSION, TermEntry, TermPattern, TermsFile};
pub use wire::{blocklist_schema, terms_schema};
