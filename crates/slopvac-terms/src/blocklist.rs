//! Word blocklists in the `[[entries]]` word, part of speech and reason format.
//!
//! A blocklist is opt-in and every entry needs a reason. Loading fails on a
//! missing or wrong `schema_version` (a 2.x blocklist has none), a missing
//! `entries` array, an unknown key that does not start with `x-`, an unknown part of speech, a missing reason or a
//! duplicate word and part of speech pair, so a typo cannot turn into a clean
//! report. TOML, JSON and YAML (`.yml`, `.yaml`) load.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;

use crate::messages::TermsText;
use crate::{EntryProblem, ParseProblem, TermsError};

/// Parts of speech a blocklist entry can name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Pos {
    /// Noun.
    Noun,
    /// Verb.
    Verb,
    /// Adjective.
    Adjective,
    /// Adverb.
    Adverb,
    /// Preposition.
    Preposition,
    /// Conjunction.
    Conjunction,
    /// Pronoun.
    Pronoun,
    /// Article.
    Article,
}

/// Every spelling of a part of speech that a blocklist accepts, in the order the schema lists
/// them: the lowercase short and long forms, then the spaCy tags. The match is case-sensitive
/// and does not trim. [`Pos::parse`] reads this table and the schema's `enum` is written from
/// it, so the two cannot differ.
pub(crate) const POS_FORMS: [(&str, Pos); 25] = [
    ("n", Pos::Noun),
    ("noun", Pos::Noun),
    ("v", Pos::Verb),
    ("verb", Pos::Verb),
    ("adj", Pos::Adjective),
    ("adjective", Pos::Adjective),
    ("adv", Pos::Adverb),
    ("adverb", Pos::Adverb),
    ("prep", Pos::Preposition),
    ("preposition", Pos::Preposition),
    ("conj", Pos::Conjunction),
    ("conjunction", Pos::Conjunction),
    ("pron", Pos::Pronoun),
    ("pronoun", Pos::Pronoun),
    ("art", Pos::Article),
    ("article", Pos::Article),
    ("NOUN", Pos::Noun),
    ("VERB", Pos::Verb),
    ("ADJ", Pos::Adjective),
    ("ADV", Pos::Adverb),
    ("ADP", Pos::Preposition),
    ("CCONJ", Pos::Conjunction),
    ("SCONJ", Pos::Conjunction),
    ("PRON", Pos::Pronoun),
    ("DET", Pos::Article),
];

/// The spellings of [`POS_FORMS`], for the schema's `enum`.
pub(crate) fn pos_names() -> Vec<&'static str> {
    POS_FORMS.iter().map(|(form, _)| *form).collect()
}

/// The pattern of a word and of a reason: at least one character that is not white space. The
/// schema publishes it, and the reader refuses a word or a reason that is blank after
/// trimming; a property test holds the two to one verdict, including the code points where
/// the engines read white space differently.
pub(crate) const NON_BLANK_PATTERN: &str = r"\S";

impl Pos {
    /// Parse a part of speech exactly as the blocklist schema lists it.
    ///
    /// The match is case-sensitive and does not trim: the lowercase short and
    /// long forms, and the uppercase spaCy tags.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        POS_FORMS
            .iter()
            .find(|(form, _)| *form == raw)
            .map(|(_, pos)| *pos)
    }
}

/// One refused word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlocklistEntry {
    /// The word, lower-cased and trimmed.
    pub word: String,
    /// The part of speech it is refused as.
    pub pos: Pos,
    /// Why it is refused.
    pub reason: String,
    /// Optional note on what to write instead.
    pub replacement: Option<String>,
}

/// A loaded blocklist, keyed by word and part of speech.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Blocklist {
    entries: BTreeMap<(String, Pos), BlocklistEntry>,
}

#[derive(Deserialize)]
struct Raw {
    // Checked through [`Version`] first; named here so `other` does not hold it.
    #[serde(rename = "schema_version")]
    _schema_version: Option<serde::de::IgnoredAny>,
    entries: Option<Vec<RawEntry>>,
    #[serde(flatten)]
    #[allow(
        clippy::zero_sized_map_values,
        reason = "only the key names are reported"
    )]
    other: BTreeMap<String, serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
struct RawEntry {
    word: Option<String>,
    pos: Option<String>,
    reason: Option<String>,
    replacement: Option<String>,
    #[serde(flatten)]
    #[allow(
        clippy::zero_sized_map_values,
        reason = "only the key names are checked"
    )]
    other: BTreeMap<String, serde::de::IgnoredAny>,
}

/// The only `schema_version` of a blocklist file this crate reads.
pub const BLOCKLIST_SCHEMA_VERSION: u32 = slopvac_model::SchemaVersion::VALUE as u32;

/// Require `schema_version = 3`. A 2.x blocklist has none.
fn check_version(path: &str, declared: Option<&serde_json::Value>) -> Result<(), TermsError> {
    match declared {
        Some(found) if found.as_u64() == Some(u64::from(BLOCKLIST_SCHEMA_VERSION)) => Ok(()),
        Some(found) => Err(TermsError::SchemaVersion {
            path: path.to_owned(),
            found: found.to_string(),
        }),
        None => Err(TermsError::MissingSchemaVersion {
            path: path.to_owned(),
        }),
    }
}

/// The `schema_version` of a blocklist file, read on its own so a file from a newer slopvac is
/// refused for its version before its other fields are decoded.
#[derive(Deserialize)]
struct Version {
    // Kept as a value so a quoted `"3"` stays a string instead of coercing to 3.
    schema_version: Option<serde_json::Value>,
}

/// Read a blocklist file's raw records after checking its `schema_version`.
///
/// A declared version that is not this build's is refused before the other fields are decoded,
/// so a file from a newer slopvac gets the version refusal. A missing version (a 2.x blocklist)
/// is checked after decoding, so the migrator still sees the file's own type errors at their
/// lines.
fn read_versioned(path: &str, format: &str, text: &str) -> Result<Raw, TermsError> {
    let version: Version = read_raw(path, format, text)?;
    if version.schema_version.is_some() {
        check_version(path, version.schema_version.as_ref())?;
    }
    let raw: Raw = read_raw(path, format, text)?;
    if version.schema_version.is_none() {
        check_version(path, None)?;
    }
    Ok(raw)
}

/// Read the text of a blocklist file into `T`.
fn read_raw<T: serde::de::DeserializeOwned>(
    path: &str,
    format: &str,
    text: &str,
) -> Result<T, TermsError> {
    let raw: T = match format {
        "toml" => toml::from_str(text).map_err(|e| {
            TermsError::invalid_at_offset(path, text, e.span().map(|span| span.start))
        })?,
        "json" => serde_json::from_str(text).map_err(|e| {
            TermsError::invalid(path, (e.line() > 0).then(|| (e.line(), e.column())))
        })?,
        // `no_schema` rejects unquoted numbers and booleans in string fields,
        // as TOML and JSON do.
        "yml" | "yaml" => {
            let mut options = serde_saphyr::Options::default();
            options.no_schema = true;
            // `n` and `v` are part-of-speech codes, not YAML 1.1 booleans.
            options.strict_booleans = true;
            serde_saphyr::from_str_with_options(text, options).map_err(|e| {
                let at = e.location().and_then(|at| {
                    Some((
                        usize::try_from(at.line()).ok()?,
                        usize::try_from(at.column()).ok()?,
                    ))
                });
                TermsError::invalid(path, at)
            })?
        }
        other => {
            return Err(TermsError::malformed(
                path,
                TermsText::BadSuffix {
                    suffix: other.to_owned(),
                }
                .to_string(),
            ));
        }
    };
    Ok(raw)
}

impl Blocklist {
    /// Add the entries of `other` that this blocklist does not have. An entry for the same word
    /// and part of speech that is already here wins, so list the most specific file first.
    pub fn merge(&mut self, other: Self) {
        for (key, entry) in other.entries {
            self.entries.entry(key).or_insert(entry);
        }
    }

    /// Number of entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the blocklist has no entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The entry for `word` as `pos`, if refused. The word match ignores case.
    #[must_use]
    pub fn lookup(&self, word: &str, pos: Pos) -> Option<&BlocklistEntry> {
        self.entries.get(&(word.to_lowercase(), pos))
    }

    /// Every entry, ordered by word then part of speech.
    pub fn iter(&self) -> impl Iterator<Item = &BlocklistEntry> {
        self.entries.values()
    }

    /// Read a blocklist file. The suffix picks the format: `.toml`, `.json`, `.yml` or `.yaml`.
    ///
    /// # Errors
    /// Unreadable or malformed files and invalid entries.
    pub fn load(path: &Path) -> Result<Self, TermsError> {
        Self::load_labeled(path, &path.display().to_string())
    }

    /// Like [`Blocklist::load`], naming the file `shown` in errors. Pass a label that is
    /// relative to the project root, so an error never carries an absolute path.
    ///
    /// # Errors
    /// As [`Blocklist::load`].
    pub fn load_labeled(path: &Path, shown: &str) -> Result<Self, TermsError> {
        let shown = shown.to_owned();
        let text = crate::read::read_existing(path, &shown, crate::MAX_TERMS_FILE_BYTES)?;
        let suffix = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        Self::parse(&shown, &suffix, &text)
    }

    /// Parse blocklist text of the given format (`toml`, `json`, `yml` or `yaml`).
    ///
    /// # Errors
    /// As [`Blocklist::load`].
    pub fn parse(path: &str, format: &str, text: &str) -> Result<Self, TermsError> {
        let raw = read_versioned(path, format, text)?;
        let Some(records) = raw.entries else {
            return Err(TermsError::missing_array(
                path,
                ParseProblem::MissingEntriesArray,
                TermsText::MissingEntries.to_string(),
            ));
        };
        let unknown = |key: String, parent: Option<String>| TermsError::UnknownKey {
            path: path.to_owned(),
            key,
            parent,
        };
        if let Some(key) = raw.other.keys().find(|k| !k.starts_with("x-")) {
            return Err(unknown(key.clone(), None));
        }
        let entry_err = |problem: EntryProblem, number: usize, message: String| TermsError::Entry {
            path: path.to_owned(),
            message,
            number: Some(number),
            problem,
        };
        let mut entries = BTreeMap::new();
        let mut at: BTreeMap<(String, Pos), usize> = BTreeMap::new();
        for (index, record) in records.into_iter().enumerate() {
            let number = index + 1;
            if let Some(key) = record.other.keys().find(|k| !k.starts_with("x-")) {
                let parent = format!("entries[{number}]");
                return Err(unknown(format!("{parent}.{key}"), Some(parent)));
            }
            let word = record.word.unwrap_or_default().trim().to_lowercase();
            if word.is_empty() {
                return Err(entry_err(
                    EntryProblem::MissingWord,
                    number,
                    TermsText::EntryNoWord { number }.to_string(),
                ));
            }
            let raw_pos = record.pos.unwrap_or_default();
            let Some(pos) = Pos::parse(&raw_pos) else {
                return Err(entry_err(
                    EntryProblem::UnknownPos,
                    number,
                    TermsText::EntryUnknownPos {
                        word,
                        pos: format!("{raw_pos:?}"),
                    }
                    .to_string(),
                ));
            };
            let reason = record.reason.unwrap_or_default().trim().to_owned();
            if reason.is_empty() {
                return Err(entry_err(
                    EntryProblem::MissingReason,
                    number,
                    TermsText::EntryNoReason {
                        word,
                        pos: format!("{pos:?}"),
                    }
                    .to_string(),
                ));
            }
            let key = (word.clone(), pos);
            if let Some(first) = at.get(&key) {
                return Err(entry_err(
                    EntryProblem::Duplicate,
                    number,
                    TermsText::EntryDuplicate {
                        word,
                        pos: format!("{pos:?}"),
                        first: *first,
                        number,
                    }
                    .to_string(),
                ));
            }
            at.insert(key.clone(), number);
            entries.insert(
                key,
                BlocklistEntry {
                    word,
                    pos,
                    reason,
                    replacement: record
                        .replacement
                        .map(|r| r.trim().to_owned())
                        .filter(|r| !r.is_empty()),
                },
            );
        }
        Ok(Self { entries })
    }
}
