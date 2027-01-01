//! The messages `slopvac-terms` reports: error text, validation sentences, command output
//! and help.
//!
//! Three catalogs hold them. [`TermsMessage`] renders each [`crate::TermsError`] variant.
//! [`TermsText`] holds the sentences with parameters: what is wrong with an entry, and what
//! `slopvac terms` prints. [`TermsPhrase`] holds fixed phrases, which callers read as
//! `&'static str` through [`TermsPhrase::as_static`]. The binary registers the three through
//! [`message_entries`], [`text_entries`] and [`phrase_entries`].

use slopvac_messages::{Catalog, Entry};

/// The text of each [`crate::TermsError`] variant.
#[derive(Debug, Clone, PartialEq, Eq, Catalog)]
pub(crate) enum TermsMessage {
    /// A terms or blocklist file could not be read, or an output could not be written.
    #[code("terms-error-io")]
    #[text("cannot read {path}: {message}")]
    Io {
        #[display_path]
        path: String,
        message: String,
    },
    /// A changed terms file was not written, because another command holds its lock or it
    /// changed since the command read it.
    #[code("terms-error-write-conflict")]
    #[text(
        "{path} is being changed by another command, or changed after slopvac read it, so nothing was written. Run the command again."
    )]
    WriteConflict {
        #[display_path]
        path: String,
    },
    /// A changed terms file was not written, because the write does not follow its path.
    #[code("terms-error-write-unsafe")]
    #[text(
        "{path} leads outside the root of its config through a symlink, so nothing was written. Pass --files with the file to change."
    )]
    WriteUnsafe {
        #[display_path]
        path: String,
    },
    /// A terms or blocklist file is larger than the terms file cap.
    #[code("terms-file-too-large")]
    #[message("{path} is larger than {cap} bytes")]
    FileTooLarge {
        #[display_path]
        path: String,
        #[count]
        cap: u64,
    },
    /// The files that one `terms suggest` run reads are larger than its input budget together.
    #[code("terms-suggest-inputs-too-large")]
    #[message("{path} takes the files that terms suggest reads over {cap} bytes in all")]
    InputsTooLarge {
        #[display_path]
        path: String,
        #[count]
        cap: u64,
    },
    /// The rows that one `terms list --patterns` run stages are larger than its cap together.
    #[code("terms-patterns-too-large")]
    #[message("{path} takes the rows that terms list --patterns prints over {cap} bytes in all")]
    PatternsTooLarge {
        #[display_path]
        path: String,
        #[count]
        cap: u64,
    },
    /// A file is larger than its size cap. The code names the cap that applies.
    #[code("terms-error-too-large")]
    #[text("[{code}] {path} is larger than {cap} bytes")]
    TooLarge {
        code: String,
        #[display_path]
        path: String,
        #[count]
        cap: u64,
    },
    /// A file is not valid for its format. The message is a fixed sentence.
    #[code("terms-error-parse")]
    #[text("cannot parse {path}: {message}")]
    Parse {
        #[display_path]
        path: String,
        message: String,
    },
    /// A file is not valid for its format at a line and column. The message is a fixed
    /// sentence.
    #[code("terms-error-parse-at")]
    #[text("cannot parse {path} at line {line}, column {column}: {message}")]
    ParseAt {
        #[display_path]
        path: String,
        #[count]
        line: usize,
        #[count]
        column: usize,
        message: String,
    },
    /// A blocklist has no `schema_version`, as a 2.x blocklist.
    #[code("terms-error-missing-schema-version")]
    #[text(
        "{path}: missing `schema_version`; a 3.0 blocklist sets `schema_version = 3`. Run `slopvac migrate` to move a 2.x blocklist to 3.0"
    )]
    MissingSchemaVersion {
        #[display_path]
        path: String,
    },
    /// A file declares a `schema_version` that is not 3. The value is the file's own text, so it is not shown.
    #[code("terms-error-schema-version")]
    #[text(
        "{path}: `schema_version` is not supported, expected the integer 3. Run `slopvac migrate` to move an older file to 3.0"
    )]
    SchemaVersion {
        #[display_path]
        path: String,
        found: String,
    },
    /// A file declares a `schema_version` newer than this build reads.
    #[code("terms-error-schema-version-newer")]
    #[text(
        "{path}: `schema_version` is newer than this slopvac reads; this build reads {supported}"
    )]
    SchemaVersionNewer {
        #[display_path]
        path: String,
        found: String,
        supported: String,
    },
    /// A file has a top-level key the schema does not define. The key is the file's text, so
    /// it is not named.
    #[code("terms-error-unknown-key")]
    #[text(
        "{path}: unknown top-level key; only the schema's keys and keys that start with `x-` are allowed"
    )]
    UnknownKey {
        #[display_path]
        path: String,
    },
    /// An entry has a key the schema does not define. The entry shows as `terms[3]`.
    #[code("terms-error-unknown-key-in")]
    #[text(
        "{path}: unknown key in {parent}; only the schema's keys and keys that start with `x-` are allowed"
    )]
    UnknownKeyIn {
        #[display_path]
        path: String,
        parent: String,
    },
    /// A term or blocklist entry at no known position is invalid. The problem is a fixed
    /// phrase.
    #[code("terms-error-entry")]
    #[text("{path}: an entry {problem}")]
    Entry {
        #[display_path]
        path: String,
        problem: String,
    },
    /// The entry at a one-based position is invalid. The problem is a fixed phrase.
    #[code("terms-error-entry-numbered")]
    #[text("{path}: entry {number} {problem}")]
    EntryNumbered {
        #[display_path]
        path: String,
        #[count]
        number: usize,
        problem: String,
    },
}

/// Sentences with parameters: entry problems, import problems and command output.
#[derive(Debug, Clone, PartialEq, Eq, Catalog)]
pub(crate) enum TermsText {
    /// A terms entry has an empty term.
    #[code("terms-entry-term-empty")]
    #[text("term is empty")]
    TermEmpty,
    /// A terms entry at a position has an empty term.
    #[code("terms-entry-term-empty-at")]
    #[text("term {number} is empty")]
    TermEmptyAt {
        #[count]
        number: usize,
    },
    /// A term sets both casing modes.
    #[code("terms-entry-conflicting-casing")]
    #[text("term `{term}` sets both ignore_case and case_sensitive")]
    ConflictingCasing { term: String },
    /// A term has a kind that is not a kebab-case label. The kind shows quoted.
    #[code("terms-entry-bad-kind")]
    #[text("term `{term}` has kind {kind}; use a kebab-case label such as `product`")]
    BadKind { term: String, kind: String },
    /// A term has an empty variant.
    #[code("terms-entry-empty-variant")]
    #[text("term `{term}` has an empty variant")]
    EmptyVariant { term: String },
    /// A term lists a variant twice.
    #[code("terms-entry-repeated-variant")]
    #[text("term `{term}` lists variant `{variant}` twice")]
    RepeatedVariant { term: String, variant: String },
    /// Two terms have the same canonical spelling.
    #[code("terms-entry-duplicate-term")]
    #[text("duplicate term `{term}`")]
    DuplicateTerm { term: String },
    /// The term to add is already in the file.
    #[code("terms-entry-term-exists")]
    #[text("term `{term}` already exists")]
    TermExists { term: String },
    /// A terms file has no `terms` array.
    #[code("terms-file-missing-array")]
    #[text("missing `terms` array; use `terms = []` for an empty list")]
    MissingTermsArray,
    /// A blocklist file has a suffix that names no known format.
    #[code("terms-blocklist-bad-suffix")]
    #[text("unrecognized suffix `{suffix}`; use .toml, .json, .yml or .yaml")]
    BadSuffix { suffix: String },
    /// A blocklist has no `entries` array. Its other keys are the file's text, so none is
    /// named.
    #[code("terms-blocklist-missing-entries")]
    #[text("no `entries` array. Each word is an `[[entries]]` table")]
    MissingEntries,
    /// A blocklist entry has no word.
    #[code("terms-blocklist-entry-no-word")]
    #[text("entry {number} has no `word`")]
    EntryNoWord {
        #[count]
        number: usize,
    },
    /// A blocklist entry has a part of speech that is not recognised. The value shows quoted.
    #[code("terms-blocklist-entry-unknown-pos")]
    #[text(
        "entry `{word}` has an unrecognized `pos` {pos}; use noun, verb, adjective, adverb, preposition, conjunction, pronoun or article"
    )]
    EntryUnknownPos { word: String, pos: String },
    /// A blocklist entry has no reason.
    #[code("terms-blocklist-entry-no-reason")]
    #[text("entry `{word}` ({pos}) has no `reason`; every refused word needs one")]
    EntryNoReason { word: String, pos: String },
    /// Two blocklist entries name the same word and part of speech.
    #[code("terms-blocklist-entry-duplicate")]
    #[text("duplicate entry `{word}` ({pos}) at entries {first} and {number}")]
    EntryDuplicate {
        word: String,
        pos: String,
        #[count]
        first: usize,
        #[count]
        number: usize,
    },
    /// The import source is a cspell YAML config.
    #[code("terms-import-cspell-yaml")]
    #[text("cspell YAML configs are not supported; convert the file to JSON")]
    CspellYaml,
    /// An edit would leave the terms file as text that does not load, so nothing is written.
    #[code("terms-edit-invalid")]
    #[text("the edit would leave an invalid terms file, so the file is unchanged")]
    EditInvalid,
    /// A codespell `ignore-words-list` is a TOML array.
    #[code("terms-import-words-array")]
    #[text("ignore-words-list: TOML arrays are not supported; use a comma-separated string")]
    IgnoreWordsArray,
    /// A codespell `ignore-words-list` has an unbalanced quote.
    #[code("terms-import-words-quote")]
    #[text("ignore-words-list: unbalanced quote")]
    IgnoreWordsQuote,
    /// `terms add` added a term. The case mode follows in parentheses.
    #[code("terms-added-with-mode")]
    #[text("added {term} ({mode})")]
    AddedWithMode { term: String, mode: String },
    /// `terms suggest --accept` added a term.
    #[code("terms-added")]
    #[text("added {term}")]
    Added { term: String },
    /// `terms remove` removed a term.
    #[code("terms-removed")]
    #[text("removed {term}")]
    Removed { term: String },
    /// `terms remove` found no such term.
    #[code("terms-remove-missing")]
    #[text("no term {term} in {file}")]
    RemoveMissing {
        term: String,
        #[display_path]
        file: String,
    },
    /// `terms check` found a wrong-case term.
    #[code("terms-check-finding")]
    #[text("{file}:{line}:{column}: {found} -> {expected}")]
    CheckFinding {
        file: String,
        #[count]
        line: usize,
        #[count]
        column: usize,
        found: String,
        expected: String,
    },
    /// `terms suggest --accept` named a term that is not a suggestion.
    #[code("terms-accept-unknown")]
    #[text("`{term}` is not a suggestion; run without --accept to see them")]
    AcceptUnknown { term: String },
    /// The summary line of `terms import`.
    #[code("terms-import-summary")]
    #[text("imported {added} terms ({existing} already present, {skipped} patterns skipped)")]
    ImportSummary {
        #[count]
        added: usize,
        #[count]
        existing: usize,
        #[count]
        skipped: usize,
    },
    /// A pattern that `terms import` skipped.
    #[code("terms-import-skipped")]
    #[text("skipped pattern: {pattern}")]
    ImportSkipped { pattern: String },
}

/// Fixed phrases: problem descriptions, case modes, the word for an empty list and command
/// help. Each reads as a `&'static str`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Catalog)]
pub(crate) enum TermsPhrase {
    /// An entry has no word.
    #[code("terms-problem-missing-word")]
    #[text("has no word")]
    ProblemMissingWord,
    /// A terms entry has an empty `term`. The value is never quoted.
    #[code("terms-problem-missing-term")]
    #[text("has an empty `term`")]
    ProblemMissingTerm,
    /// An entry has an unrecognised part of speech.
    #[code("terms-problem-unknown-pos")]
    #[text("has an unrecognized part of speech")]
    ProblemUnknownPos,
    /// An entry has no reason.
    #[code("terms-problem-missing-reason")]
    #[text("has no reason")]
    ProblemMissingReason,
    /// An entry repeats another.
    #[code("terms-problem-duplicate")]
    #[text("is a duplicate")]
    ProblemDuplicate,
    /// A term sets both casing modes.
    #[code("terms-problem-conflicting-casing")]
    #[text("sets both casing modes")]
    ProblemConflictingCasing,
    /// A term has a kind that is not a kebab-case label.
    #[code("terms-problem-bad-kind")]
    #[text("has a kind that is not a kebab-case label")]
    ProblemBadKind,
    /// A term has an empty or repeated variant.
    #[code("terms-problem-bad-variant")]
    #[text("has an empty or repeated variant")]
    ProblemBadVariant,
    /// A term that `terms suggest --accept` names is not a suggestion.
    #[code("terms-problem-not-suggestion")]
    #[text("is not a suggestion; run without --accept to see them")]
    ProblemNotSuggestion,
    /// Any other problem with an entry.
    #[code("terms-problem-other")]
    #[text("is not valid")]
    ProblemOther,
    /// A `patterns` entry has an empty or blank pattern.
    #[code("terms-problem-pattern-empty")]
    #[text("of `patterns` has an empty pattern")]
    ProblemPatternEmpty,
    /// A `patterns` entry repeats an earlier pattern of the file.
    #[code("terms-problem-pattern-duplicate")]
    #[text("of `patterns` repeats an earlier pattern")]
    ProblemPatternDuplicate,
    /// A file holds more patterns than the cap.
    #[code("terms-problem-pattern-limit")]
    #[text("of `patterns` is past the limit of 64 patterns in one file")]
    ProblemPatternLimit,
    /// A `patterns` entry is longer than the cap of an authored pattern.
    #[code("terms-problem-pattern-too-long")]
    #[text("of `patterns` is longer than 8192 bytes")]
    ProblemPatternTooLong,
    /// A `patterns` entry is not a valid PCRE2 pattern.
    #[code("terms-problem-pattern-invalid")]
    #[text("of `patterns` is not a valid PCRE2 pattern")]
    ProblemPatternInvalid,
    /// A `patterns` entry can match an empty string.
    #[code("terms-problem-pattern-empty-match")]
    #[text("of `patterns` can match an empty string")]
    ProblemPatternEmptyMatch,
    /// A `patterns` entry calls a group by recursion or as a subroutine.
    #[code("terms-problem-pattern-calls-group")]
    #[text(
        "of `patterns` calls a group by recursion or as a subroutine, such as `(?R)`, `(?1)`, `(?&name)` or `\\g<name>`"
    )]
    ProblemPatternCallsGroup,
    /// A `patterns` entry holds a script run.
    #[code("terms-problem-pattern-script-run")]
    #[text(
        "of `patterns` holds a script run, such as `(*sr:…)`, `(*script_run:…)`, `(*asr:…)` or `(*atomic_script_run:…)`"
    )]
    ProblemPatternScriptRun,
    /// A `patterns` entry matches an extended grapheme cluster with `\X`.
    #[code("terms-problem-pattern-grapheme-cluster")]
    #[text("of `patterns` matches an extended grapheme cluster with `\\X`")]
    ProblemPatternGraphemeCluster,
    /// A file that its parser rejected. The parser's message can quote the file, so it is
    /// dropped.
    #[code("terms-parse-invalid")]
    #[text("the syntax or a value is not valid")]
    ParseInvalid,
    /// The case mode of a term that ignores case.
    #[code("terms-mode-ignore-case")]
    #[text("ignoring case")]
    ModeIgnoreCase,
    /// The case mode of a term that matches the exact spelling only.
    #[code("terms-mode-exact")]
    #[text("exact spelling only")]
    ModeExact,
    /// The case mode of a term that flags any other casing.
    #[code("terms-mode-flags-wrong-case")]
    #[text("flags wrong case")]
    ModeFlagsWrongCase,
    /// Command help for `terms`.
    #[code("terms-about")]
    #[text("Manage project terms")]
    About,
    /// Command help for `terms list`.
    #[code("terms-list-about")]
    #[text("List terms")]
    ListAbout,
    /// Command help for `terms search`.
    #[code("terms-search-about")]
    #[text("Find terms by a substring, in any letter case")]
    SearchAbout,
    /// Command help for `terms add`.
    #[code("terms-add-about")]
    #[text("Add a term; lower-case terms default to ignoring case")]
    AddAbout,
    /// Command help for `terms remove`.
    #[code("terms-remove-about")]
    #[text("Remove a term")]
    RemoveAbout,
    /// Command help for `terms check`.
    #[code("terms-check-about")]
    #[text("Report wrong-case terms in files; exit 1 when any are found")]
    CheckAbout,
    /// Command help for `terms suggest`.
    #[code("terms-suggest-about")]
    #[text(
        "List inferred proper nouns and acronyms that are not terms yet; nothing is written unless you name a term with --accept"
    )]
    SuggestAbout,
    /// Command help for `terms import`.
    #[code("terms-import-about")]
    #[text(
        "Import words from another tool: a Vale accept.txt, a cspell JSON config (YAML configs are not supported) or a codespell ignore list"
    )]
    ImportAbout,
    /// Help for the `--files` option.
    #[code("terms-files-help")]
    #[text(
        "Terms file (default: the files lint reads for each document; for a change, the one file that terms.files of the config lists, else .slopvac/terms.toml of the config)"
    )]
    FilesHelp,
    /// Help for the `--files` option of `terms list` and `terms search`, which take no
    /// document and read the files of the config outside every override.
    #[code("terms-files-read-help")]
    #[text("Terms file (default: the files of the config that lint reads outside every override)")]
    FilesReadHelp,
    /// Help for the `--builtin` flag.
    #[code("terms-builtin-help")]
    #[text("Include the built-in list")]
    BuiltinHelp,
    /// Help for the `--patterns` flag of `terms list`.
    #[code("terms-patterns-help")]
    #[text(
        "List the patterns of the terms files instead of the terms: the pattern, its description or -, and its file"
    )]
    PatternsHelp,
    /// Help for the `--case-sensitive` flag.
    #[code("terms-case-sensitive-help")]
    #[text("Match only the exact spelling; other casings are different words")]
    CaseSensitiveHelp,
    /// Help for the `--kind` option of `terms add`. It names every value that
    /// `shape::KNOWN_KINDS` holds; a test keeps the two in step.
    #[code("terms-kind-help")]
    #[text(
        "Kind of term: acronym, database, format, framework, identifier, jargon, language, \
         library, platform, product, proper-noun, protocol, runtime, tool or vendor. A terms \
         file may hold any kebab-case kind"
    )]
    KindHelp,
    /// Help for the `PATHS` operand of `terms suggest`.
    #[code("terms-suggest-paths-help")]
    #[text(
        "Files or directories to read. A directory is walked as lint walks it, with the exclude \
         lists of each file's config and of the configs that enclose it, or of the --config file \
         alone when it is given. The walk takes only Markdown, MDX, HTML, reStructuredText and \
         plain text, not the binary containers or configured extensions that lint also reads"
    )]
    SuggestPathsHelp,
    /// Help for the `--min` option.
    #[code("terms-min-help")]
    #[text("Only candidates seen at least N times")]
    MinHelp,
    /// Help for the `--accept` option.
    #[code("terms-accept-help")]
    #[text("Add this suggested spelling to the terms file")]
    AcceptHelp,
    /// Help of the `ListKind` argument of the `terms` command tree.
    #[code("terms-list-kind-help")]
    #[text("Only terms of this kind")]
    ListKindHelp,
    /// Help of the `Query` argument of the `terms` command tree.
    #[code("terms-query-help")]
    #[text("Text to find in a term or one of its variants")]
    QueryHelp,
    /// Help of the `Term` argument of the `terms` command tree.
    #[code("terms-term-help")]
    #[text(
        "The spelling to accept. A term with no capital letter ignores case unless --case-sensitive is given"
    )]
    TermHelp,
    /// Help of the `RemoveTerm` argument of the `terms` command tree.
    #[code("terms-remove-term-help")]
    #[text("The term to remove, spelled as the file has it")]
    RemoveTermHelp,
    /// Help of the `CheckPaths` argument of the `terms` command tree.
    #[code("terms-check-paths-help")]
    #[text("Files to check for terms spelled with the wrong case")]
    CheckPathsHelp,
    /// Help of the `Variant` argument of the `terms` command tree.
    #[code("terms-variant-help")]
    #[text("Another spelling of the term, kept with it. Repeatable")]
    VariantHelp,
    /// Help of the `IgnoreCase` argument of the `terms` command tree.
    #[code("terms-ignore-case-help")]
    #[text("Accept the term in any case. Conflicts with --case-sensitive")]
    IgnoreCaseHelp,
    /// Help of the `From` argument of the `terms` command tree.
    #[code("terms-from-help")]
    #[text("The tool that wrote the file")]
    FromHelp,
    /// Help of the `ImportFile` argument of the `terms` command tree.
    #[code("terms-import-file-help")]
    #[text("The word list to import")]
    ImportFileHelp,
}

/// The stable code of a terms or blocklist file over the terms file cap, from its catalog entry.
#[must_use]
pub fn file_too_large_code() -> &'static str {
    TermsMessage::FileTooLarge {
        path: String::new(),
        cap: 0,
    }
    .code()
}

/// The stable code of a `terms suggest` run whose files go over its input budget.
#[must_use]
pub fn inputs_too_large_code() -> &'static str {
    TermsMessage::InputsTooLarge {
        path: String::new(),
        cap: 0,
    }
    .code()
}

/// The stable code of a `terms list --patterns` run whose rows go over its cap.
#[must_use]
pub(crate) fn patterns_too_large_code() -> &'static str {
    TermsMessage::PatternsTooLarge {
        path: String::new(),
        cap: 0,
    }
    .code()
}

/// The entries of `TermsMessage`: the text of each error variant.
#[must_use]
pub fn message_entries() -> &'static [Entry] {
    TermsMessage::entries()
}

/// The entries of `TermsText`: sentences with parameters.
#[must_use]
pub fn text_entries() -> &'static [Entry] {
    TermsText::entries()
}

/// The entries of `TermsPhrase`: fixed phrases.
#[must_use]
pub fn phrase_entries() -> &'static [Entry] {
    TermsPhrase::entries()
}
#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn the_accessor_gives_the_catalog_code_of_an_oversized_file() {
        assert_eq!(file_too_large_code(), "terms-file-too-large");
    }

    #[test]
    fn the_accessor_gives_the_catalog_code_of_oversized_pattern_rows() {
        assert_eq!(patterns_too_large_code(), "terms-patterns-too-large");
    }
}
