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
    /// A genre definition breaks a rule of the genre schema; the reason follows the genre id.
    #[code("context-genre-invalid")]
    #[text("genre `{genre}`: {reason}")]
    GenreInvalid { genre: String, reason: String },
    /// A genre id is not lowercase kebab-case.
    #[code("context-genre-id-not-slug")]
    #[text("id must be lowercase kebab-case")]
    GenreIdNotSlug,
    /// A genre text field is empty.
    #[code("context-genre-field-empty")]
    #[text("{what} needs at least one character")]
    GenreFieldEmpty { what: String },
    /// An `extends` entry is not a genre name.
    #[code("context-genre-extends-entry-invalid")]
    #[text("`extends` entry `{entry}` is not a genre name")]
    GenreExtendsEntryInvalid { entry: String },
    /// An `extends` list names a genre twice.
    #[code("context-genre-extends-repeats")]
    #[text("`extends` repeats `{entry}`")]
    GenreExtendsRepeats { entry: String },
    /// A `styles` entry is not a style name.
    #[code("context-genre-styles-entry-invalid")]
    #[text("`styles` entry `{entry}` is not a style name")]
    GenreStylesEntryInvalid { entry: String },
    /// A `contexts` entry is not a context tag.
    #[code("context-genre-contexts-entry-invalid")]
    #[text("`contexts` entry `{entry}` is not a context tag (lowercase kebab-case)")]
    GenreContextsEntryInvalid { entry: String },
    /// A `contexts` list names a tag twice.
    #[code("context-genre-contexts-repeats")]
    #[text("`contexts` repeats `{entry}`")]
    GenreContextsRepeats { entry: String },
    /// A genre sets a key that is no rule or category.
    #[code("context-genre-key-invalid")]
    #[text("`{key}` is not a rule or category name")]
    GenreKeyInvalid { key: String },
    /// A genre budget or weight is below zero.
    #[code("context-genre-budget-negative")]
    #[text("budgets and weights are at least 0")]
    GenreBudgetNegative,
    /// A genre `min_score` is not above zero.
    #[code("context-genre-min-score-zero")]
    #[text("`min_score` must be greater than 0")]
    GenreMinScoreZero,
    /// A `detect` block has no signal.
    #[code("context-genre-signals-missing")]
    #[text("`detect.signals` needs at least one signal")]
    GenreSignalsMissing,
    /// A signal weight is not above zero.
    #[code("context-genre-signal-weight-zero")]
    #[text("signal weight must be greater than 0")]
    GenreSignalWeightZero,
    /// A signal lacks the field its kind needs.
    #[code("context-genre-signal-field-missing")]
    #[text("a `{kind}` signal is missing its field")]
    GenreSignalFieldMissing { kind: String },
    /// A signal sets a field its kind does not take.
    #[code("context-genre-signal-field-unexpected")]
    #[text("a `{kind}` signal does not take `{name}`")]
    GenreSignalFieldUnexpected { kind: String, name: String },
    /// A signal field is empty.
    #[code("context-genre-signal-field-empty")]
    #[text("signal fields need at least one character")]
    GenreSignalFieldEmpty,
    /// A pack name is not a plugin id.
    #[code("context-plugin-id-invalid")]
    #[text("`{pack}` is not a plugin id")]
    PluginIdInvalid { pack: String },
    /// Two genres share an id.
    #[code("context-genre-defined-twice")]
    #[text("genre `{genre}` is defined twice")]
    GenreDefinedTwice { genre: String },
    /// Two genres of one plugin share an id.
    #[code("context-genre-defined-twice-in-plugin")]
    #[text("genre `{genre}` is defined twice in plugin `{pack}`")]
    GenreDefinedTwiceInPlugin { genre: String, pack: String },
    /// A genre extends one that no definition provides.
    #[code("context-genre-extends-unknown")]
    #[text("genre `{genre}` extends unknown genre `{parent}`")]
    GenreExtendsUnknown { genre: String, parent: String },
    /// A tag given for a genre is not a context tag.
    #[code("context-genre-context-tag-invalid")]
    #[text("genre `{genre}`: `{tag}` is not a context tag (lowercase kebab-case)")]
    GenreContextTagInvalid { genre: String, tag: String },
    /// A genre extends itself through its parents.
    #[code("context-genre-extends-cycle")]
    #[text("genre `{genre}` has an `extends` cycle")]
    GenreExtendsCycle { genre: String },
    /// The reason line of a genre that front matter declares.
    #[code("context-reason-front-matter")]
    #[text("`genre: {id}`")]
    ReasonFrontMatter { id: String },
    /// The reason line of a genre that a `[[genres]]` block assigns.
    #[code("context-reason-path-glob")]
    #[text("`[[genres]]` block {index} matches `{rel}`")]
    ReasonPathGlob {
        #[count]
        index: usize,
        rel: String,
    },
    /// A file declares another schema version than the reader supports.
    #[code("context-schema-version-mismatch")]
    #[text("{what}: schema_version is {found}, expected {expected}")]
    SchemaVersionMismatch {
        what: String,
        #[count]
        found: u64,
        #[count]
        expected: u64,
    },
    /// A genre file sets a key that is neither known nor an `x-` extension.
    #[code("context-unknown-field")]
    #[text("unknown field `{key}`")]
    UnknownField { key: String },
    /// What the extension reader expects of a mapping.
    #[code("context-extensions-expected")]
    #[text("only known keys and keys that start with `x-`")]
    ExtensionsExpected,
    /// What a unit-variant reader expects, as a list of names.
    #[code("context-one-of-names")]
    #[text("one of {names}")]
    OneOfNames { names: String },
    /// What the string reader expects.
    #[code("context-string-expected")]
    #[text("a string")]
    StringExpected,
    /// What the category settings reader expects.
    #[code("context-category-settings-expected")]
    #[text("a rule level or a table of category settings")]
    CategorySettingsExpected,
    /// What the budget reader expects.
    #[code("context-number-or-budget-none")]
    #[text("a number or `{none}`")]
    NumberOrBudgetNone { none: &'static str },
    /// The evidence of a context tag that a genre declares.
    #[code("context-evidence-declared")]
    #[text("declared by genre `{genre}`")]
    EvidenceDeclared { genre: String },
    /// The evidence of a tag taken from the first paragraph of a section.
    #[code("context-evidence-first-paragraph")]
    #[text("{evidence} (first paragraph of the section)")]
    EvidenceFirstParagraph { evidence: String },
    /// The evidence of a tag taken from the next sentence.
    #[code("context-evidence-next-sentence")]
    #[text("{found} (next sentence)")]
    EvidenceNextSentence { found: String },
    /// The evidence of a tag taken from the previous sentence.
    #[code("context-evidence-previous-sentence")]
    #[text("{found} (previous sentence)")]
    EvidencePreviousSentence { found: String },
    /// The evidence of a tag that an expectation label sets.
    #[code("context-evidence-label")]
    #[text("{kind}: expectation label")]
    EvidenceLabel { kind: String },
    /// The evidence of a requirement with a normative word.
    #[code("context-evidence-normative-marker")]
    #[text("requirement: normative marker `{word}`")]
    EvidenceNormativeMarker { word: String },
    /// The evidence of a requirement with a negated imperative.
    #[code("context-evidence-negated-imperative")]
    #[text("requirement: negated imperative")]
    EvidenceNegatedImperative,
    /// The evidence of a requirement with a negated literal.
    #[code("context-evidence-negated-literal")]
    #[text("requirement: negated literal `{text}`")]
    EvidenceNegatedLiteral { text: String },
    /// The evidence of an invariant with an enforcement verb.
    #[code("context-evidence-enforcement-verb")]
    #[text("enforced-invariant: enforcement verb `{verb}`")]
    EvidenceEnforcementVerb { verb: String },
    /// The evidence of an invariant with a mechanism clause.
    #[code("context-evidence-mechanism-clause")]
    #[text("enforced-invariant: mechanism clause `{clause}`")]
    EvidenceMechanismClause { clause: String },
    /// The evidence of a structural tagger that declares none: the tagger and its scope.
    #[code("context-evidence-structural")]
    #[text("{tagger}: {scope}")]
    EvidenceStructural { tagger: String, scope: String },
    /// Help for the genre command.
    #[code("context-genre-command-about")]
    #[text("Print the genre of each file, with scores and the reasons for the choice")]
    GenreCommandAbout,
    /// Help for the `--assign` option.
    #[code("context-genre-assign-help")]
    #[text("Assign a genre to files that match a glob, as a `[[genres]]` block would")]
    GenreAssignHelp,
    /// Help for the `FILE` operands of `genre`, which classifies plain text only.
    #[code("context-genre-files-help")]
    #[text(
        "Plain-text files and directories, selected as lint selects them. A file that lint reads through an extractor, such as a DOCX or a mapped suffix, is refused with input-unsupported. A file whose own config sets code-comments mode is refused with genre-code-comments-mode"
    )]
    GenreFilesHelp,
    /// The source label of an explicit genre.
    #[code("context-genre-source-explicit")]
    #[text("explicit")]
    GenreSourceExplicit,
    /// The source label of a detected genre.
    #[code("context-genre-source-detected")]
    #[text("detected")]
    GenreSourceDetected,
    /// The source label of the default genre.
    #[code("context-genre-source-default")]
    #[text("default")]
    GenreSourceDefault,
    /// The first line of a genre result.
    #[code("context-genre-result-header")]
    #[text("{path}: {id} ({origin})")]
    GenreResultHeader {
        path: String,
        id: String,
        origin: String,
    },
    /// One reason line of a genre result.
    #[code("context-genre-result-reason")]
    #[text("{signal}: {detail}")]
    GenreResultReason { signal: String, detail: String },
    /// The score line of a genre result.
    #[code("context-genre-result-scores")]
    #[text("scores: {scores}")]
    GenreResultScores { scores: String },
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
    ENTRIES.get_or_init(|| [ContextMessage::entries(), GenreSchemaError::entries()].concat())
}

#[cfg(test)]
mod tests {
    use super::ContextMessage::*;
    use super::*;

    fn check(cases: Vec<(ContextMessage, &str)>) {
        for (message, text) in cases {
            assert_eq!(message.to_string(), text);
        }
    }

    /// The migrated literals keep their exact bytes.
    #[test]
    fn migrated_genre_validation_messages_render_their_former_text() {
        check(vec![
            (
                GenreInvalid {
                    genre: "g".into(),
                    reason: "r".into(),
                },
                "genre `g`: r",
            ),
            (GenreIdNotSlug, "id must be lowercase kebab-case"),
            (
                GenreFieldEmpty {
                    what: "title".into(),
                },
                "title needs at least one character",
            ),
            (
                GenreExtendsEntryInvalid { entry: "E".into() },
                "`extends` entry `E` is not a genre name",
            ),
            (
                GenreExtendsRepeats { entry: "e".into() },
                "`extends` repeats `e`",
            ),
            (
                GenreStylesEntryInvalid { entry: "s".into() },
                "`styles` entry `s` is not a style name",
            ),
            (
                GenreContextsEntryInvalid { entry: "C".into() },
                "`contexts` entry `C` is not a context tag (lowercase kebab-case)",
            ),
            (
                GenreContextsRepeats { entry: "c".into() },
                "`contexts` repeats `c`",
            ),
            (
                GenreKeyInvalid { key: "k".into() },
                "`k` is not a rule or category name",
            ),
            (GenreBudgetNegative, "budgets and weights are at least 0"),
            (GenreMinScoreZero, "`min_score` must be greater than 0"),
            (
                GenreSignalsMissing,
                "`detect.signals` needs at least one signal",
            ),
            (
                GenreSignalWeightZero,
                "signal weight must be greater than 0",
            ),
            (
                GenreSignalFieldMissing {
                    kind: "path".into(),
                },
                "a `path` signal is missing its field",
            ),
            (
                GenreSignalFieldUnexpected {
                    kind: "path".into(),
                    name: "key".into(),
                },
                "a `path` signal does not take `key`",
            ),
        ]);
    }

    /// The migrated literals keep their exact bytes.
    #[test]
    fn migrated_evidence_and_schema_messages_render_their_former_text() {
        check(vec![
            (StringExpected, "a string"),
            (
                CategorySettingsExpected,
                "a rule level or a table of category settings",
            ),
            (
                GenreSignalFieldEmpty,
                "signal fields need at least one character",
            ),
            (
                PluginIdInvalid { pack: "P".into() },
                "`P` is not a plugin id",
            ),
            (
                GenreDefinedTwice { genre: "g".into() },
                "genre `g` is defined twice",
            ),
            (
                GenreDefinedTwiceInPlugin {
                    genre: "g".into(),
                    pack: "p".into(),
                },
                "genre `g` is defined twice in plugin `p`",
            ),
            (
                GenreExtendsUnknown {
                    genre: "g".into(),
                    parent: "q".into(),
                },
                "genre `g` extends unknown genre `q`",
            ),
            (
                GenreContextTagInvalid {
                    genre: "g".into(),
                    tag: "T".into(),
                },
                "genre `g`: `T` is not a context tag (lowercase kebab-case)",
            ),
            (
                GenreExtendsCycle { genre: "g".into() },
                "genre `g` has an `extends` cycle",
            ),
            (ReasonFrontMatter { id: "g".into() }, "`genre: g`"),
            (
                ReasonPathGlob {
                    index: 2,
                    rel: "a.md".into(),
                },
                "`[[genres]]` block 2 matches `a.md`",
            ),
            (
                SchemaVersionMismatch {
                    what: "genre `g`".into(),
                    found: 2,
                    expected: 1,
                },
                "genre `g`: schema_version is 2, expected 1",
            ),
            (UnknownField { key: "k".into() }, "unknown field `k`"),
            (
                ExtensionsExpected,
                "only known keys and keys that start with `x-`",
            ),
            (
                OneOfNames {
                    names: "[\"a\"]".into(),
                },
                r#"one of ["a"]"#,
            ),
            (NumberOrBudgetNone { none: "none" }, "a number or `none`"),
            (
                EvidenceDeclared { genre: "g".into() },
                "declared by genre `g`",
            ),
            (
                EvidenceFirstParagraph {
                    evidence: "e".into(),
                },
                "e (first paragraph of the section)",
            ),
        ]);
    }

    /// The migrated literals keep their exact bytes.
    #[test]
    fn migrated_command_text_messages_render_their_former_text() {
        check(vec![
            (
                EvidenceNextSentence { found: "f".into() },
                "f (next sentence)",
            ),
            (
                EvidencePreviousSentence { found: "f".into() },
                "f (previous sentence)",
            ),
            (EvidenceLabel { kind: "k".into() }, "k: expectation label"),
            (
                EvidenceNormativeMarker {
                    word: "must".into(),
                },
                "requirement: normative marker `must`",
            ),
            (EvidenceNegatedImperative, "requirement: negated imperative"),
            (
                EvidenceNegatedLiteral { text: "t".into() },
                "requirement: negated literal `t`",
            ),
            (
                EvidenceEnforcementVerb { verb: "v".into() },
                "enforced-invariant: enforcement verb `v`",
            ),
            (
                EvidenceMechanismClause { clause: "c".into() },
                "enforced-invariant: mechanism clause `c`",
            ),
            (
                EvidenceStructural {
                    tagger: "t".into(),
                    scope: "sentence".into(),
                },
                "t: sentence",
            ),
            (
                GenreCommandAbout,
                "Print the genre of each file, with scores and the reasons for the choice",
            ),
            (
                GenreAssignHelp,
                "Assign a genre to files that match a glob, as a `[[genres]]` block would",
            ),
            (GenreSourceExplicit, "explicit"),
            (GenreSourceDetected, "detected"),
            (GenreSourceDefault, "default"),
            (
                GenreResultHeader {
                    path: "a.md".into(),
                    id: "g".into(),
                    origin: "default".into(),
                },
                "a.md: g (default)",
            ),
            (
                GenreResultReason {
                    signal: "s".into(),
                    detail: "d".into(),
                },
                "s: d",
            ),
            (
                GenreResultScores {
                    scores: "g 1".into(),
                },
                "scores: g 1",
            ),
        ]);
    }
}
