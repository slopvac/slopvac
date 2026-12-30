use thiserror::Error;

use crate::messages::{TermsMessage, TermsPhrase};

/// What is wrong with a term or blocklist entry, without any of the entry's text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum EntryProblem {
    /// A blocklist entry has no word.
    MissingWord,
    /// A terms entry has an empty term.
    MissingTerm,
    /// A blocklist entry has a part of speech that is not recognised.
    UnknownPos,
    /// A blocklist entry has no reason.
    MissingReason,
    /// Two entries name the same word and part of speech, or the same term.
    Duplicate,
    /// A term sets both casing modes.
    ConflictingCasing,
    /// A term has a kind that is not a kebab-case label.
    BadKind,
    /// A term has an empty variant, or lists a variant twice.
    BadVariant,
    /// A term that `terms suggest --accept` names is not one of the suggestions.
    NotASuggestion,
    /// Any other problem with an entry.
    Other,
    /// A `patterns` entry has an empty or blank pattern.
    PatternEmpty,
    /// A `patterns` entry repeats an earlier pattern of the file.
    PatternDuplicate,
    /// The file holds more than [`MAX_TERM_PATTERNS`](crate::MAX_TERM_PATTERNS) patterns.
    PatternLimit,
    /// A pattern is longer than the cap of an authored pattern.
    PatternTooLong,
    /// A pattern does not compile.
    PatternInvalid,
    /// A pattern can match an empty string.
    PatternEmptyMatch,
    /// A pattern calls a group: a recursion such as `(?R)` or a subroutine call such as
    /// `(?1)`, `(?&name)` or `\g<name>`.
    PatternCallsGroup,
    /// A pattern holds a script run: `(*sr:…)`, `(*script_run:…)`, `(*asr:…)` or
    /// `(*atomic_script_run:…)`.
    PatternScriptRun,
    /// A pattern matches an extended grapheme cluster with `\X`.
    PatternGraphemeCluster,
}

impl EntryProblem {
    /// A fixed description that holds no user text.
    #[must_use]
    pub const fn describe(self) -> &'static str {
        match self {
            Self::MissingWord => TermsPhrase::ProblemMissingWord,
            Self::MissingTerm => TermsPhrase::ProblemMissingTerm,
            Self::UnknownPos => TermsPhrase::ProblemUnknownPos,
            Self::MissingReason => TermsPhrase::ProblemMissingReason,
            Self::Duplicate => TermsPhrase::ProblemDuplicate,
            Self::ConflictingCasing => TermsPhrase::ProblemConflictingCasing,
            Self::BadKind => TermsPhrase::ProblemBadKind,
            Self::BadVariant => TermsPhrase::ProblemBadVariant,
            Self::NotASuggestion => TermsPhrase::ProblemNotSuggestion,
            Self::Other => TermsPhrase::ProblemOther,
            Self::PatternEmpty => TermsPhrase::ProblemPatternEmpty,
            Self::PatternDuplicate => TermsPhrase::ProblemPatternDuplicate,
            Self::PatternLimit => TermsPhrase::ProblemPatternLimit,
            Self::PatternTooLong => TermsPhrase::ProblemPatternTooLong,
            Self::PatternInvalid => TermsPhrase::ProblemPatternInvalid,
            Self::PatternEmptyMatch => TermsPhrase::ProblemPatternEmptyMatch,
            Self::PatternCallsGroup => TermsPhrase::ProblemPatternCallsGroup,
            Self::PatternScriptRun => TermsPhrase::ProblemPatternScriptRun,
            Self::PatternGraphemeCluster => TermsPhrase::ProblemPatternGraphemeCluster,
        }
        .as_static()
    }
}

/// Why a file was refused as not valid for its format, without any of its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ParseProblem {
    /// The parser rejected the syntax or a value.
    Invalid,
    /// A terms file has no `terms` array.
    MissingTermsArray,
    /// A blocklist has no `entries` array.
    MissingEntriesArray,
    /// Any other fixed reason, such as an unsupported import source.
    Other,
}

/// Why a terms or blocklist file could not be loaded.
///
/// `Display` names the file, the place and the kind of problem, never a term, a key or other
/// text the file holds, so the error can reach an error chain or a log (policies section 1.7).
/// Some fields stay raw for a caller that matches on them; `Display` never shows those.
#[derive(Error, PartialEq, Eq)]
pub enum TermsError {
    /// The file could not be read.
    #[error("{}", io_text(.path, .message))]
    Io {
        /// File path as given.
        path: String,
        /// OS message.
        message: String,
    },
    /// The file is larger than the cap. Its stable code is `terms-file-too-large`,
    /// `document-too-large` for a document, `terms-suggest-inputs-too-large` when the files
    /// of a `terms suggest` run go over its input budget, or `terms-patterns-too-large` when the
    /// rows of a `terms list --patterns` run go over their cap; `cap` is then that budget.
    #[error("{}", too_large_text(.code, .path, *.cap))]
    TooLarge {
        /// The stable code.
        code: &'static str,
        /// File path as given.
        path: String,
        /// The cap that the file exceeded, in bytes.
        cap: u64,
    },
    /// The file is not valid for its format.
    #[error("{}", parse_text(.path, .message, *.at))]
    Parse {
        /// File path as given.
        path: String,
        /// What is wrong, in a fixed sentence that holds none of the file's text. The parser's
        /// own message can quote the file, so it is dropped.
        message: String,
        /// The one-based line and column the parser points at, when it gives one.
        at: Option<(usize, usize)>,
        /// The kind of problem, for a caller that matches on it.
        problem: ParseProblem,
    },
    /// A blocklist has no `schema_version`, as a 2.x blocklist.
    #[error("{}", missing_version_text(.path))]
    MissingSchemaVersion {
        /// File path as given.
        path: String,
    },
    /// The file declares an unsupported `schema_version`.
    #[error("{}", schema_version_text(.path, .found))]
    SchemaVersion {
        /// File path as given.
        path: String,
        /// Value found, as JSON text: `2`, `"3"` or `3.5`.
        found: String,
    },
    /// The file has an unknown key.
    #[error("{}", unknown_key_text(.path, .parent.as_deref()))]
    UnknownKey {
        /// File path as given.
        path: String,
        /// Offending key, raw: it is the file's own text, so `Display` does not show it.
        key: String,
        /// The entry that holds the key, such as `terms[3]`, or `None` at the top level.
        parent: Option<String>,
    },
    /// A term or blocklist entry is invalid.
    #[error("{}", entry_text(.path, *.number, *.problem))]
    Entry {
        /// File path as given.
        path: String,
        /// What is wrong with which entry, raw: it can quote the entry, so `Display` shows
        /// `number` and `problem` instead.
        message: String,
        /// The one-based position of the entry in the file, when known.
        number: Option<usize>,
        /// The kind of problem, free of the entry's text.
        problem: EntryProblem,
    },
    /// A changed terms file was not written: it changed since it was read, or its path leads
    /// outside the directory the command may write. The file is as it was.
    #[error("{}", write_text(.path, *.problem))]
    Write {
        /// The file, as shown.
        path: String,
        /// Why the write was refused.
        problem: WriteProblem,
    },
}

/// Why a changed terms file was not written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WriteProblem {
    /// The file changed after the command read it, so its edit would undo that change.
    Conflict,
    /// The file, or a directory on its path, leads outside the root that the write is confined
    /// to, or turned into a symlink or another entry that the write does not follow.
    Unsafe,
}

/// `Debug` redacts as `Display` does: it names the variant and the fixed fields, and never a raw
/// key, an entry message, a parser message or a `schema_version` value.
impl std::fmt::Debug for TermsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io { path, .. } => f
                .debug_struct("Io")
                .field("path", path)
                .finish_non_exhaustive(),
            Self::TooLarge { code, path, cap } => f
                .debug_struct("TooLarge")
                .field("code", code)
                .field("path", path)
                .field("cap", cap)
                .finish(),
            Self::Parse {
                path, at, problem, ..
            } => f
                .debug_struct("Parse")
                .field("path", path)
                .field("at", at)
                .field("problem", problem)
                .finish_non_exhaustive(),
            Self::MissingSchemaVersion { path } => f
                .debug_struct("MissingSchemaVersion")
                .field("path", path)
                .finish(),
            Self::SchemaVersion { path, .. } => f
                .debug_struct("SchemaVersion")
                .field("path", path)
                .finish_non_exhaustive(),
            Self::UnknownKey { path, parent, .. } => f
                .debug_struct("UnknownKey")
                .field("path", path)
                .field("parent", parent)
                .finish_non_exhaustive(),
            Self::Entry {
                path,
                number,
                problem,
                ..
            } => f
                .debug_struct("Entry")
                .field("path", path)
                .field("number", number)
                .field("problem", problem)
                .finish_non_exhaustive(),
            Self::Write { path, problem } => f
                .debug_struct("Write")
                .field("path", path)
                .field("problem", problem)
                .finish(),
        }
    }
}

fn write_text(path: &str, problem: WriteProblem) -> String {
    let path = path.to_owned();
    match problem {
        WriteProblem::Conflict => TermsMessage::WriteConflict { path },
        WriteProblem::Unsafe => TermsMessage::WriteUnsafe { path },
    }
    .to_string()
}

fn io_text(path: &str, message: &str) -> String {
    TermsMessage::Io {
        path: path.to_owned(),
        message: message.to_owned(),
    }
    .to_string()
}

fn too_large_text(code: &str, path: &str, cap: u64) -> String {
    if code == crate::file_too_large_code() {
        return TermsMessage::FileTooLarge {
            path: path.to_owned(),
            cap,
        }
        .to_string();
    }
    if code == crate::messages::inputs_too_large_code() {
        return TermsMessage::InputsTooLarge {
            path: path.to_owned(),
            cap,
        }
        .to_string();
    }
    if code == crate::messages::patterns_too_large_code() {
        return TermsMessage::PatternsTooLarge {
            path: path.to_owned(),
            cap,
        }
        .to_string();
    }
    TermsMessage::TooLarge {
        code: code.to_owned(),
        path: path.to_owned(),
        cap,
    }
    .to_string()
}

fn parse_text(path: &str, message: &str, at: Option<(usize, usize)>) -> String {
    match at {
        Some((line, column)) => TermsMessage::ParseAt {
            path: path.to_owned(),
            line,
            column,
            message: message.to_owned(),
        }
        .to_string(),
        None => TermsMessage::Parse {
            path: path.to_owned(),
            message: message.to_owned(),
        }
        .to_string(),
    }
}

fn missing_version_text(path: &str) -> String {
    TermsMessage::MissingSchemaVersion {
        path: path.to_owned(),
    }
    .to_string()
}

fn schema_version_text(path: &str, found: &str) -> String {
    if newer_version(found) {
        return TermsMessage::SchemaVersionNewer {
            path: path.to_owned(),
            found: found.to_owned(),
            supported: slopvac_model::SchemaVersion::VALUE.to_string(),
        }
        .to_string();
    }
    TermsMessage::SchemaVersion {
        path: path.to_owned(),
        found: found.to_owned(),
    }
    .to_string()
}

/// Whether `found`, a `schema_version` as JSON text, is a whole number above the one this build
/// reads.
fn newer_version(found: &str) -> bool {
    found
        .parse::<u64>()
        .is_ok_and(|n| n > u64::from(slopvac_model::SchemaVersion::VALUE))
}

fn unknown_key_text(path: &str, parent: Option<&str>) -> String {
    match parent {
        Some(parent) => TermsMessage::UnknownKeyIn {
            path: path.to_owned(),
            parent: parent.to_owned(),
        }
        .to_string(),
        None => TermsMessage::UnknownKey {
            path: path.to_owned(),
        }
        .to_string(),
    }
}

fn entry_text(path: &str, number: Option<usize>, problem: EntryProblem) -> String {
    let problem = problem.describe().to_owned();
    match number {
        Some(number) => TermsMessage::EntryNumbered {
            path: path.to_owned(),
            number,
            problem,
        }
        .to_string(),
        None => TermsMessage::Entry {
            path: path.to_owned(),
            problem,
        }
        .to_string(),
    }
}

impl TermsError {
    /// The refusal of entry `number` of `patterns` for `problem`. The pattern is the file's own
    /// text, so the message holds only the fixed description.
    #[must_use]
    pub fn pattern(path: &str, number: usize, problem: EntryProblem) -> Self {
        Self::Entry {
            path: path.to_owned(),
            message: problem.describe().to_owned(),
            number: Some(number),
            problem,
        }
    }

    /// The refusal of a file its parser rejected at `at`, a one-based line and column. The
    /// parser's message is dropped, because it can quote the file. A column of zero, which
    /// `serde_json` reports at the end of input right after a newline, becomes column 1.
    pub(crate) fn invalid(path: &str, at: Option<(usize, usize)>) -> Self {
        let at = at.map(|(line, column)| (line, column.max(1)));
        Self::Parse {
            path: path.to_owned(),
            message: TermsPhrase::ParseInvalid.as_static().to_owned(),
            at,
            problem: ParseProblem::Invalid,
        }
    }

    /// [`TermsError::invalid`] at byte `offset` of `text`, when the parser gives one.
    pub(crate) fn invalid_at_offset(path: &str, text: &str, offset: Option<usize>) -> Self {
        let at = offset.and_then(|offset| {
            let index = slopvac_model::SourceIndex::new(text, slopvac_model::BomMode::Disk);
            let at = index.line_col(offset.min(text.len())).ok()?;
            Some((at.line(), at.column()))
        });
        Self::invalid(path, at)
    }

    /// The refusal of a file for a reason that holds none of its text.
    pub(crate) fn malformed(path: &str, message: String) -> Self {
        Self::Parse {
            path: path.to_owned(),
            message,
            at: None,
            problem: ParseProblem::Other,
        }
    }

    /// The refusal of a file that lacks a required array.
    pub(crate) fn missing_array(path: &str, problem: ParseProblem, message: String) -> Self {
        Self::Parse {
            path: path.to_owned(),
            message,
            at: None,
            problem,
        }
    }

    /// Whether this is a `schema_version` newer than this build reads, which an upgrade of
    /// slopvac fixes and `slopvac migrate` does not.
    #[must_use]
    pub fn is_newer_version(&self) -> bool {
        matches!(self, Self::SchemaVersion { found, .. } if newer_version(found))
    }

    /// The same error for the entry at one-based position `number`, when it is an entry error
    /// that does not name one yet.
    #[must_use]
    pub fn at_entry(mut self, at: usize) -> Self {
        if let Self::Entry { number, .. } = &mut self
            && number.is_none()
        {
            *number = Some(at);
        }
        self
    }
}
