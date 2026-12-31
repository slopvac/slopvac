//! The shape of `.slopvac/terms.toml`, as `schemas/v3/terms.schema.json`
//! defines it.
//!
//! Only `term` is required in an entry. Unknown keys are errors except keys
//! that start with `x-`, which are ignored.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;

use crate::messages::TermsText;
use crate::{EntryProblem, ParseProblem, TermsError};

/// One term.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermEntry {
    /// Canonical spelling.
    pub term: String,
    /// Other accepted spellings, such as `K8s`. Non-empty and unique.
    pub variants: Vec<String>,
    /// Kebab-case label such as `product`, `language`, `protocol` or `acronym`.
    pub kind: Option<String>,
    /// Accept any casing; the term is then an allow-list entry only.
    pub ignore_case: bool,
    /// Match only the exact spelling. Other casings are different words, so
    /// ordinary words such as `Go` never produce a finding.
    pub case_sensitive: bool,
}

impl TermEntry {
    /// Check the entry against the terms schema: non-empty term, kebab-case
    /// kind, non-empty and unique variants, and at most one casing mode.
    /// `path` is used in messages only.
    ///
    /// # Errors
    /// [`TermsError::Entry`] naming the first problem.
    pub(crate) fn validate(&self, path: &str) -> Result<(), TermsError> {
        let err = |problem: EntryProblem, message: String| TermsError::Entry {
            path: path.to_owned(),
            message,
            number: None,
            problem,
        };
        if self.term.chars().count() < MIN_TEXT_LEN || self.term.trim().is_empty() {
            return Err(err(
                EntryProblem::MissingTerm,
                TermsText::TermEmpty.to_string(),
            ));
        }
        if self.ignore_case && self.case_sensitive {
            return Err(err(
                EntryProblem::ConflictingCasing,
                TermsText::ConflictingCasing {
                    term: self.term.clone(),
                }
                .to_string(),
            ));
        }
        if let Some(kind) = self.kind.as_deref().filter(|k| !is_kebab_label(k)) {
            return Err(err(
                EntryProblem::BadKind,
                TermsText::BadKind {
                    term: self.term.clone(),
                    kind: format!("{kind:?}"),
                }
                .to_string(),
            ));
        }
        let mut variants = BTreeSet::new();
        for v in &self.variants {
            if v.chars().count() < MIN_TEXT_LEN {
                return Err(err(
                    EntryProblem::BadVariant,
                    TermsText::EmptyVariant {
                        term: self.term.clone(),
                    }
                    .to_string(),
                ));
            }
            if !variants.insert(v.as_str()) {
                return Err(err(
                    EntryProblem::BadVariant,
                    TermsText::RepeatedVariant {
                        term: self.term.clone(),
                        variant: v.clone(),
                    }
                    .to_string(),
                ));
            }
        }
        Ok(())
    }
}

/// One entry of `patterns`: a PCRE2 pattern whose matches exempt their span from the lexical
/// rules, as an occurrence of a term does, so a project can declare its own identifiers.
/// The reader checks only that it is not blank and not repeated; the host compiles and bounds
/// it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermPattern {
    /// The pattern, case-sensitive.
    pub pattern: String,
    /// What the pattern matches, for people.
    pub description: Option<String>,
}

/// The most entries of `patterns` in one terms file.
pub const MAX_TERM_PATTERNS: usize = 64;

/// A parsed terms file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermsFile {
    /// Schema version of the file; must be 3.
    pub schema_version: u32,
    /// The terms, in file order.
    pub terms: Vec<TermEntry>,
    /// The patterns, in file order.
    pub patterns: Vec<TermPattern>,
}

/// The only `schema_version` of a terms file this crate reads.
pub const TERMS_SCHEMA_VERSION: u32 = slopvac_model::SchemaVersion::VALUE as u32;

/// The pattern a `kind` must match: a kebab-case label. The terms schema publishes it from here,
/// and `is_kebab_label` checks it; a property test holds the two to one verdict.
pub(crate) const KIND_PATTERN: &str = slopvac_model::SLUG;

/// The kinds `terms add --kind` accepts: the example values the terms schema names (`product`,
/// `language`, `protocol`, `acronym`, `proper-noun`, `identifier`, `jargon`) and the kinds the
/// built-in terms use. A terms file may still hold any kebab-case label.
pub(crate) const KNOWN_KINDS: [&str; 15] = [
    "acronym",
    "database",
    "format",
    "framework",
    "identifier",
    "jargon",
    "language",
    "library",
    "platform",
    "product",
    "proper-noun",
    "protocol",
    "runtime",
    "tool",
    "vendor",
];

/// The fewest characters of a term and of a variant, counted before any trimming. The schema
/// states it as `minLength`, and the reader refuses a shorter one. A term must also have a
/// character that is not white space, which [`TERM_PATTERN`] states.
pub(crate) const MIN_TEXT_LEN: usize = 1;

/// The pattern of a term: at least one character that is not white space, as `str::trim` reads
/// it. The class lists the Unicode `White_Space` code points one by one, because the portable
/// subset has no `\s` and the engines read `\s` differently at U+0085 and U+FEFF. A property
/// test holds this pattern and the reader to one verdict. A variant has no such pattern: the
/// reader does not trim it.
pub(crate) const TERM_PATTERN: &str =
    "[^\\u0009-\\u000D \\u0085\\u00A0\\u1680\\u2000-\\u200A\\u2028\\u2029\\u202F\\u205F\\u3000]";

/// Whether a casing mode is on when the file does not say. The schema publishes it as the
/// `default` of both modes.
pub(crate) const DEFAULT_CASING: bool = false;

/// [`DEFAULT_CASING`] as the function that serde's `default` attribute takes.
pub(crate) fn default_casing() -> bool {
    DEFAULT_CASING
}

#[derive(Deserialize)]
struct RawFile {
    schema_version: u32,
    terms: Option<Vec<RawTerm>>,
    patterns: Option<Vec<RawPattern>>,
    #[serde(flatten)]
    extra: BTreeMap<String, toml::Value>,
}

#[derive(Deserialize)]
struct RawPattern {
    pattern: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(flatten)]
    extra: BTreeMap<String, toml::Value>,
}

#[derive(Deserialize)]
struct RawTerm {
    term: String,
    #[serde(default)]
    variants: Vec<String>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default = "default_casing")]
    ignore_case: bool,
    #[serde(default = "default_casing")]
    case_sensitive: bool,
    #[serde(flatten)]
    extra: BTreeMap<String, toml::Value>,
}

/// Whether `kind` matches `^[a-z][a-z0-9-]*$`.
fn is_kebab_label(kind: &str) -> bool {
    let mut chars = kind.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Check the `patterns` entries: no unknown key, no blank or repeated pattern, and at most
/// [`MAX_TERM_PATTERNS`]. An error names the entry by its place in `patterns`.
fn parse_patterns(path: &str, raw: Vec<RawPattern>) -> Result<Vec<TermPattern>, TermsError> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(raw.len().min(MAX_TERM_PATTERNS));
    for (i, p) in raw.into_iter().enumerate() {
        let number = i + 1;
        if let Some(key) = p.extra.keys().find(|k| !k.starts_with("x-")) {
            let parent = format!("patterns[{number}]");
            return Err(TermsError::UnknownKey {
                path: path.to_owned(),
                key: format!("{parent}.{key}"),
                parent: Some(parent),
            });
        }
        let problem = if number > MAX_TERM_PATTERNS {
            Some(EntryProblem::PatternLimit)
        } else if p.pattern.trim().is_empty() {
            Some(EntryProblem::PatternEmpty)
        } else if !seen.insert(p.pattern.clone()) {
            Some(EntryProblem::PatternDuplicate)
        } else {
            None
        };
        if let Some(problem) = problem {
            return Err(TermsError::pattern(path, number, problem));
        }
        out.push(TermPattern {
            pattern: p.pattern,
            description: p.description,
        });
    }
    Ok(out)
}

impl TermsFile {
    /// The bundled terms file.
    ///
    /// # Panics
    /// If the bundled data is malformed; the crate's tests prevent that.
    #[must_use]
    #[expect(clippy::expect_used, reason = "tests prove the bundled data parses")]
    pub fn builtin() -> Self {
        Self::parse("builtin terms", include_str!("../data/builtin.toml"))
            .expect("bundled terms file is valid")
    }

    /// Parse terms TOML. `path` is used in messages only.
    ///
    /// # Errors
    /// Bad TOML or shape, wrong `schema_version`, unknown non-`x-` keys, and
    /// empty or duplicate terms.
    pub fn parse(path: &str, text: &str) -> Result<Self, TermsError> {
        let raw: RawFile = toml::from_str(text).map_err(|e| {
            TermsError::invalid_at_offset(path, text, e.span().map(|span| span.start))
        })?;
        if raw.schema_version != TERMS_SCHEMA_VERSION {
            return Err(TermsError::SchemaVersion {
                path: path.to_owned(),
                found: raw.schema_version.to_string(),
            });
        }
        let entry_err = |problem: EntryProblem, number: usize, message: String| TermsError::Entry {
            path: path.to_owned(),
            message,
            number: Some(number),
            problem,
        };
        let unknown = |key: String, parent: Option<String>| TermsError::UnknownKey {
            path: path.to_owned(),
            key,
            parent,
        };
        if let Some(key) = raw.extra.keys().find(|k| !k.starts_with("x-")) {
            return Err(unknown(key.clone(), None));
        }
        let Some(raw_terms) = raw.terms else {
            return Err(TermsError::missing_array(
                path,
                ParseProblem::MissingTermsArray,
                TermsText::MissingTermsArray.to_string(),
            ));
        };
        let mut seen = BTreeSet::new();
        let mut terms = Vec::with_capacity(raw_terms.len());
        for (i, t) in raw_terms.into_iter().enumerate() {
            if let Some(key) = t.extra.keys().find(|k| !k.starts_with("x-")) {
                let parent = format!("terms[{}]", i + 1);
                return Err(unknown(format!("{parent}.{key}"), Some(parent)));
            }
            let entry = TermEntry {
                term: t.term,
                variants: t.variants,
                kind: t.kind,
                ignore_case: t.ignore_case,
                case_sensitive: t.case_sensitive,
            };
            if entry.term.chars().count() < MIN_TEXT_LEN || entry.term.trim().is_empty() {
                return Err(entry_err(
                    EntryProblem::MissingTerm,
                    i + 1,
                    TermsText::TermEmptyAt { number: i + 1 }.to_string(),
                ));
            }
            entry.validate(path).map_err(|e| e.at_entry(i + 1))?;
            if !seen.insert(entry.term.clone()) {
                return Err(entry_err(
                    EntryProblem::Duplicate,
                    i + 1,
                    TermsText::DuplicateTerm {
                        term: entry.term.clone(),
                    }
                    .to_string(),
                ));
            }
            terms.push(entry);
        }
        let patterns = parse_patterns(path, raw.patterns.unwrap_or_default())?;
        Ok(Self {
            schema_version: raw.schema_version,
            terms,
            patterns,
        })
    }

    /// Read and parse a terms file.
    ///
    /// # Errors
    /// As [`TermsFile::parse`], plus read failures.
    pub fn load(path: &std::path::Path) -> Result<Self, TermsError> {
        Self::load_labeled(path, &path.display().to_string())
    }

    /// Like [`TermsFile::load`], naming the file `shown` in errors. Pass a label that is
    /// relative to the project root, so an error never carries an absolute path.
    ///
    /// # Errors
    /// As [`TermsFile::load`].
    pub fn load_labeled(path: &std::path::Path, shown: &str) -> Result<Self, TermsError> {
        let shown = shown.to_owned();
        let text = crate::read::read_existing(path, &shown, crate::MAX_TERMS_FILE_BYTES)?;
        Self::parse(&shown, &text)
    }
}
