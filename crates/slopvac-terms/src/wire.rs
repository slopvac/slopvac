//! Schema-only types for the terms file and the blocklist.
//!
//! The readers in [`crate::shape`] and [`crate::blocklist`] validate a document themselves, so
//! each error keeps its entry number and its coded reason. These types describe the same
//! documents so the generator can write `schemas/v3/terms.schema.json` and
//! `schemas/v3/blocklist.schema.json`. No code reads a value of them. The casing defaults, the
//! part-of-speech spellings, the length floor and the schema version come from constants the
//! readers also read. The kind pattern and the non-blank pattern are bound to the readers'
//! predicates by property tests in `tests/schema_patterns.rs`, and
//! `slopvac-schemas/tests/terms_agreement.rs` runs the conformance corpus through both sides.

use schemars::generate::Contract;
use schemars::transform::RecursiveTransform;
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde_json::Value;
use slopvac_model::{SchemaVersion, absent_not_null, schema_settings, x_extensions};

use crate::blocklist::{NON_BLANK_PATTERN, pos_names};
use crate::shape::{KIND_PATTERN, MAX_TERM_PATTERNS, MIN_TEXT_LEN, TERM_PATTERN, default_casing};

/// The generator both schemas use: the shared v3 settings, for what a reader accepts. Every
/// member is absent or a real value, never `null`, so each `Option` loses the `null`
/// alternative schemars adds.
fn generator() -> SchemaGenerator {
    schema_settings(Contract::Deserialize)
        .with_transform(RecursiveTransform(absent_not_null))
        .into_generator()
}

/// The schema of a terms file, with its `$defs`. `slopvac-schemas` writes it to
/// `schemas/v3/terms.schema.json`.
#[must_use]
pub fn terms_schema() -> Value {
    generator()
        .into_root_schema_for::<TermsDocument>()
        .to_value()
}

/// The schema of a blocklist, with its `$defs`. `slopvac-schemas` writes it to
/// `schemas/v3/blocklist.schema.json`.
#[must_use]
pub fn blocklist_schema() -> Value {
    generator()
        .into_root_schema_for::<BlocklistDocument>()
        .to_value()
}

// A string of at least `MIN_TEXT_LEN` characters.
#[derive(JsonSchema)]
#[schemars(inline, with = "String", extend("minLength" = MIN_TEXT_LEN))]
pub(crate) struct Text;

// A string of at least `MIN_TEXT_LEN` characters, one of which is not white space.
#[derive(JsonSchema)]
#[schemars(inline, with = "String", extend("minLength" = MIN_TEXT_LEN, "pattern" = TERM_PATTERN))]
pub(crate) struct TermText;

#[derive(JsonSchema)]
#[schemars(transform = x_extensions)]
#[expect(
    dead_code,
    reason = "schema only: the derive reads the fields and no code reads a value"
)]
pub(crate) struct TermsDocument {
    schema_version: SchemaVersion,
    terms: Vec<Term>,
    /// Patterns whose matches exempt their span from the lexical rules, as an occurrence of a
    /// term does, so a project can declare its own identifiers. At most 64 in one file.
    #[schemars(extend("maxItems" = MAX_TERM_PATTERNS))]
    patterns: Option<Vec<Pattern>>,
}

/// One pattern. Matching is case-sensitive. A host refuses, at load, a pattern that does not
/// compile, is longer than 8192 bytes, can match an empty string, calls a group by recursion
/// or as a subroutine, such as `(?R)`, `(?1)` or `\g<name>`, holds a script run, such as
/// `(*sr:…)` or `(*atomic_script_run:…)`, or matches an extended grapheme cluster with `\X`,
/// and bounds the search work of the patterns on each document. A backreference is not a call.
/// A match that consumes no text exempts nothing.
#[derive(JsonSchema)]
#[schemars(transform = x_extensions)]
#[expect(
    dead_code,
    reason = "schema only: the derive reads the fields and no code reads a value"
)]
pub(crate) struct Pattern {
    /// A PCRE2 pattern. A finding of a lexical rule that lies wholly inside one of its matches,
    /// within one block, is dropped. Patterns in one file are unique.
    pattern: TermText,
    /// What the pattern matches, for people.
    description: Option<String>,
}

/// One term. Only `term` is required. The canonical spelling is `term`. A listed variant is an
/// accepted alternative spelling: the casing check does not flag it.
#[derive(JsonSchema)]
#[schemars(transform = closed_term)]
#[expect(
    dead_code,
    reason = "schema only: the derive reads the fields and no code reads a value"
)]
#[expect(
    clippy::struct_field_names,
    reason = "the member is named `term` in the published file"
)]
pub(crate) struct Term {
    /// The canonical spelling. When, trimmed, it holds an uppercase letter or a space, its
    /// occurrences exempt their span from the lexical rules (pattern, token, substitution and
    /// capitalization rules, spelling included). A lowercase single word exempts nothing.
    term: TermText,
    /// More spellings of the term. The same exemption applies to each variant on its own.
    #[schemars(extend("uniqueItems" = true))]
    variants: Option<Vec<Text>>,
    /// What the term is, as any kebab-case label. Examples: product, language, protocol,
    /// acronym, proper-noun, identifier and jargon. `slopvac terms add --kind` lists the kinds
    /// it accepts. A check may treat acronyms and identifiers differently from prose words.
    #[schemars(extend("pattern" = KIND_PATTERN))]
    kind: Option<String>,
    /// Accept any casing. The term then works as an allow-list entry and no casing finding
    /// fires for it.
    #[serde(default = "default_casing")]
    ignore_case: bool,
    /// Match only the exact spelling of `term` and its variants. Other casings are different
    /// words and never flag. For names that are also common words, such as Go, Rust, React,
    /// Windows and REST: `go` in running text is not a finding. Cannot combine with
    /// ignore_case.
    #[expect(
        clippy::doc_markdown,
        reason = "the description names the member `ignore_case` as the published text does"
    )]
    #[serde(default = "default_casing")]
    case_sensitive: bool,
}

/// A closed object, and the two casing modes exclude each other: a term never sets both to
/// true.
fn closed_term(schema: &mut Schema) {
    x_extensions(schema);
    schema.insert(
        "not".into(),
        Value::from(json_schema!({
            "required": ["ignore_case", "case_sensitive"],
            "properties": {
                "ignore_case": {"const": true},
                "case_sensitive": {"const": true},
            },
        })),
    );
}

#[derive(JsonSchema)]
#[schemars(transform = x_extensions)]
#[expect(
    dead_code,
    reason = "schema only: the derive reads the fields and no code reads a value"
)]
pub(crate) struct BlocklistDocument {
    schema_version: SchemaVersion,
    entries: Vec<BlocklistEntry>,
}

// A part of speech, spelled as the blocklist lists it.
#[derive(JsonSchema)]
#[schemars(inline, with = "String", extend("enum" = pos_names()))]
pub(crate) struct PosForm;

/// One refused word. The word is trimmed and lower-cased on load. A word and part of speech
/// pair appears once. The vocabulary rules match only an entry whose part of speech is a noun,
/// verb, adjective or adverb and whose word is three or more letters and nothing else. Lint
/// skips any other entry: 2.x had no rule for the other parts of speech, and the tagger
/// cannot tag a shorter word, or one with a digit or a symbol, reliably. Lint reports
/// `vocabulary-no-taggable-entries` only when no entry is left to match.
#[derive(JsonSchema)]
#[schemars(transform = x_extensions)]
#[expect(
    dead_code,
    reason = "schema only: the derive reads the fields and no code reads a value"
)]
pub(crate) struct BlocklistEntry {
    #[schemars(extend("pattern" = NON_BLANK_PATTERN))]
    word: String,
    /// Part of speech. The values are case-sensitive and load as their long form: the
    /// lowercase short and long forms, and the spaCy tags NOUN, VERB, ADJ, ADV, ADP, CCONJ,
    /// SCONJ, PRON and DET.
    pos: PosForm,
    /// Why the word is refused. Required: an entry with no reason cannot be reviewed.
    #[schemars(extend("pattern" = NON_BLANK_PATTERN))]
    reason: String,
    /// A note on what to write instead.
    replacement: Option<String>,
}
