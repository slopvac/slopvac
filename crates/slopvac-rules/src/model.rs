//! The typed v3 rule and category model. It mirrors `rule.schema.json` and
//! `category.schema.json`; `docs/contract/rules.md` states the semantics.
//!
//! `Deserialize` rejects what the schemas reject: unknown keys are errors, `x-` keys are
//! ignored, and the cross-field constraints hold. The generated schemas come from
//! [`crate::rule_file_schema`] and [`crate::category_schema`].

// `PlaceholderSource` has one variant today and gains more when a second source appears.
#![allow(clippy::zero_sized_map_values)]

use std::collections::{BTreeMap, HashSet};
use std::fmt;

use schemars::{JsonSchema, json_schema};
use serde::de::{self, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use slopvac_model::{
    AiSignal, CategoryId, ContextTag, Density, GenreId, NonEmptyString, SLUG, SchemaVersion,
    Severity, if_then, x_extensions,
};

use crate::ext::{Extensions, UniqueVec, ValueError, is_slug, present, text_newtype};
use crate::messages::RulesMessage;
use crate::schema::Kind;

text_newtype!(
    /// Rule id inside its category: a lower-case letter, then lower-case letters, digits and
    /// hyphens.
    LocalRuleId,
    false,
    "Rule id inside its category. The qualified RuleId is <plugin>:<category>.<id>, built from \
     the plugin manifest, the category id and this id.",
    "rule id",
    |s| is_slug(s, '-'),
    SLUG
);
text_newtype!(
    /// A name the engine resolves: a structure or vocabulary check, an exception or a
    /// detector. A lower-case letter, then lower-case letters, digits and hyphens.
    Slug,
    true,
    "",
    "name",
    |s| is_slug(s, '-'),
    SLUG
);
text_newtype!(
    /// A profile name, the key of a density budget. A lower-case letter, then lower-case
    /// letters, digits and hyphens.
    ProfileName,
    true,
    "",
    "profile name",
    |s| is_slug(s, '-'),
    SLUG
);
text_newtype!(
    /// A metric name: a lower-case letter, then lower-case letters, digits and underscores.
    MetricName,
    true,
    "",
    "metric name",
    |s| is_slug(s, '_'),
    r"^[a-z][a-z0-9_]*(?![\s\S])"
);
text_newtype!(
    /// A placeholder in a pattern: an upper-case letter, then upper-case letters, digits and
    /// underscores.
    PlaceholderName,
    true,
    "",
    "placeholder name",
    |s| {
        let mut chars = s.chars();
        chars.next().is_some_and(|c| c.is_ascii_uppercase())
            && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
    },
    r"^[A-Z][A-Z0-9_]*(?![\s\S])"
);
text_newtype!(
    /// An issue-qualified STE rule number such as `9:1.2` or `9:GR-2`.
    SteRef,
    true,
    "",
    "STE reference",
    is_ste_ref,
    r"^(?:[0-9]+:[0-9]+\.[0-9]+|[0-9]+:GR-[0-9]+)(?![\s\S])"
);

fn is_ste_ref(s: &str) -> bool {
    let digits = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
    let Some((issue, rest)) = s.split_once(':') else {
        return false;
    };
    if !digits(issue) {
        return false;
    }
    match rest.strip_prefix("GR-") {
        Some(n) => digits(n),
        None => rest
            .split_once('.')
            .is_some_and(|(a, b)| digits(a) && digits(b)),
    }
}

/// A PCRE2 pattern (10.43 or later). It holds no `\uXXXX` or `\UXXXXXXXX` escape: write the
/// literal character or `\x{X...}`. The loader compiles the rest.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Pcre2Pattern(String);

impl Pcre2Pattern {
    /// Validate and wrap a pattern.
    pub fn new(value: impl Into<String>) -> Result<Self, ValueError> {
        let value = value.into();
        if value.is_empty() || has_unicode_escape(&value) {
            Err(ValueError::new("PCRE2 pattern", value))
        } else {
            Ok(Self(value))
        }
    }

    /// The pattern source.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Whether `pattern` holds a `\u` or `\U` escape that is not itself escaped.
fn has_unicode_escape(pattern: &str) -> bool {
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        if c == '\\' && matches!(chars.next(), Some('u' | 'U')) {
            return true;
        }
    }
    false
}

impl TryFrom<String> for Pcre2Pattern {
    type Error = ValueError;
    fn try_from(value: String) -> Result<Self, ValueError> {
        Self::new(value)
    }
}

impl From<Pcre2Pattern> for String {
    fn from(p: Pcre2Pattern) -> Self {
        p.0
    }
}

impl JsonSchema for Pcre2Pattern {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Pcre2Pattern".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        // Matches when, reading escapes from the start, one escape is `\u` or `\U`. An escaped
        // backslash (`\\`) is one escape, so `\\u` is not a Unicode escape.
        schemars::json_schema!({
            "description": "A PCRE2 pattern (10.43 or later). The pattern may not contain a \\uXXXX \
                or \\UXXXXXXXX escape: write the literal character, or \\x{X...} in rule data \
                written for v3. A lookbehind must have a finite maximum length, so + , * and {n,} \
                are not allowed inside one. A lookbehind branch of variable length may match at most \
                255 characters, and a pattern with one runs without the JIT. The schema rejects the \
                \\u and \\U escapes; the loader compiles the rest.",
            "type": "string",
            "minLength": 1,
            "not": {"pattern": r"^(?:[^\\]|\\[^uU])*\\[uU]"},
        })
    }
}

/// A category weight: a finite number, never negative.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(try_from = "f64", into = "f64")]
pub struct Weight(f64);

impl Weight {
    /// The default weight, 1.
    pub const ONE: Self = Self(1.0);

    /// Wrap a weight, rejecting NaN, infinity and negatives.
    pub fn new(value: f64) -> Result<Self, ValueError> {
        if value.is_finite() && value >= 0.0 {
            Ok(Self(value))
        } else {
            Err(ValueError::new("weight", value.to_string()))
        }
    }

    /// The number.
    #[must_use]
    pub const fn get(self) -> f64 {
        self.0
    }
}

impl TryFrom<f64> for Weight {
    type Error = ValueError;
    fn try_from(value: f64) -> Result<Self, ValueError> {
        Self::new(value)
    }
}

impl From<Weight> for f64 {
    fn from(w: Weight) -> Self {
        w.0
    }
}

impl JsonSchema for Weight {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Weight".into()
    }

    fn inline_schema() -> bool {
        true
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({"type": "number", "minimum": 0, "default": 1.0})
    }
}

/// Which text units a rule sees. prose is every prose block without code, URLs and front
/// matter. body-sentence is sentence minus heading and table blocks. raw is the unparsed source
/// and is for formatting rules only. diagram-label is the labels and notes of a diagram, and only
/// a diagram label check reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[schemars(extend("default" = "prose"))]
pub enum Scope {
    /// Every prose block without code, URLs and front matter.
    #[default]
    Prose,
    /// Headings.
    Heading,
    /// Sentences.
    Sentence,
    /// Sentences outside headings and tables.
    BodySentence,
    /// Paragraphs.
    Paragraph,
    /// The whole document.
    Document,
    /// The unparsed source, for formatting rules.
    Raw,
    /// The labels and notes of a diagram. Only a diagram label check reads them.
    DiagramLabel,
}

/// A block or span kind the rule must not look inside.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum BlockKind {
    /// A heading.
    Heading,
    /// A list item.
    ListItem,
    /// A code block.
    Code,
    /// Inline code.
    CodeSpan,
    /// A table.
    Table,
    /// A block quote.
    Quote,
    /// Front matter.
    FrontMatter,
}

/// Lint input surface, chosen by --mode. Its text context tag is code-comment (lint-report
/// Finding.contexts), a separate label that keeps its singular spelling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum ApplyMode {
    /// Prose files.
    Prose,
    /// Comments in source code.
    CodeComments,
}

/// A capitalization style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
#[schemars(inline)]
pub enum CapitalizationStyle {
    /// Sentence case.
    Sentence,
    /// Title case.
    Title,
    /// All lower case.
    Lower,
    /// All upper case.
    Upper,
}

/// How a measured value compares with the threshold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
#[schemars(inline)]
pub enum Comparison {
    /// Greater than.
    #[default]
    Gt,
    /// Greater than or equal.
    Gte,
    /// Less than.
    Lt,
    /// Less than or equal.
    Lte,
}

/// Where the `ai_signal` value comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
#[schemars(inline)]
pub enum AiSignalSource {
    /// Measured on a corpus.
    Measured,
    /// Taken from a catalog.
    Catalog,
    /// Not measured.
    #[default]
    Unmeasured,
}

/// The source of a placeholder's value. The only one is the locale allow list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[schemars(inline)]
pub enum PlaceholderSource {
    /// Words from the locale allow list.
    AllowedWords,
}

fn default_true() -> bool {
    true
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_true(b: &bool) -> bool {
    *b
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_false(b: &bool) -> bool {
    !*b
}

/// Literal phrases, matched at word boundaries.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "TokensMatch")]
#[schemars(transform = x_extensions, transform = Kind("tokens"))]
pub struct TokensMatch {
    /// The phrases.
    pub tokens: UniqueVec<NonEmptyString, 1>,
    /// Match regardless of case.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    #[schemars(extend("default" = true))]
    pub ignore_case: bool,
    /// Report a match written entirely in capitals. Off by default because an all-caps token
    /// is usually a keyword, an identifier or an initialism. Applies to tokens, pattern and
    /// substitution.
    #[serde(default, skip_serializing_if = "is_false")]
    #[schemars(extend("default" = false))]
    pub match_all_caps: bool,
    #[serde(flatten)]
    #[schemars(skip)]
    ext: Extensions<TokensMatch>,
}

/// A PCRE2 regular expression.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "PatternMatch")]
#[schemars(transform = x_extensions, transform = Kind("pattern"))]
pub struct PatternMatch {
    /// The pattern.
    pub pattern: Pcre2Pattern,
    /// Maps a literal placeholder string in the pattern to a configuration source. The only
    /// source is allowed-words: the loader replaces the placeholder with an alternation of the
    /// escaped ASCII alphabetic words from the locale allow list, sorted case-insensitively.
    /// With no words it becomes (?!), which never matches.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "non_empty_placeholders"
    )]
    #[schemars(transform = crate::schema::property_names, extend("minProperties" = 1))]
    pub placeholders: Option<BTreeMap<PlaceholderName, PlaceholderSource>>,
    /// Match regardless of case.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    #[schemars(extend("default" = true))]
    pub ignore_case: bool,
    /// Report a match written entirely in capitals.
    #[serde(default, skip_serializing_if = "is_false")]
    #[schemars(extend("default" = false))]
    pub match_all_caps: bool,
    /// Part-of-speech tests on the tokens of each match. A match is reported only when every
    /// entry passes. The engine tags the prose with the English Penn Treebank model at most
    /// once for each document, and only when a rule with this key has a match in it, a
    /// vocabulary rule runs on it or a metric that reads tags runs.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::pos::pos_conditions"
    )]
    pub pos: Option<UniqueVec<crate::pos::PosCondition, 1>>,
    #[serde(flatten)]
    #[schemars(skip)]
    ext: Extensions<PatternMatch>,
}

#[allow(
    clippy::zero_sized_map_values,
    reason = "`PlaceholderSource` gains variants when a second source appears"
)]
fn non_empty_placeholders<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<BTreeMap<PlaceholderName, PlaceholderSource>>, D::Error> {
    let map = BTreeMap::deserialize(deserializer)?;
    check_placeholders(&map).map_err(de::Error::custom)?;
    Ok(Some(map))
}

#[allow(
    clippy::zero_sized_map_values,
    reason = "`PlaceholderSource` gains variants when a second source appears"
)]
fn check_placeholders(map: &BTreeMap<PlaceholderName, PlaceholderSource>) -> Result<(), String> {
    if map.is_empty() {
        Err("placeholders must name at least one".into())
    } else {
        Ok(())
    }
}

impl PatternMatch {
    /// The checks a file's `placeholders` map and `pos` list pass on read: the map names at
    /// least one placeholder, and each `pos` entry passes its own check.
    fn check(&self) -> Result<(), String> {
        self.placeholders
            .as_ref()
            .map_or(Ok(()), check_placeholders)?;
        self.pos
            .iter()
            .flat_map(|list| list.iter())
            .try_for_each(crate::pos::PosCondition::check)
    }
}

/// Pattern to replacement entries, in file order. File order breaks ties between keys of the
/// same length, so it is kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Substitutions(Vec<(Pcre2Pattern, String)>);

impl Substitutions {
    /// Wrap entries built in code, under the rules a file's map obeys: at least one entry and
    /// no key twice. The order is kept.
    ///
    /// # Errors
    /// The list is empty, or a key appears twice.
    pub fn new(entries: Vec<(Pcre2Pattern, String)>) -> Result<Self, ValueError> {
        if entries.is_empty() {
            return Err(ValueError::new("substitutions", "no entry"));
        }
        let mut seen: HashSet<&Pcre2Pattern> = HashSet::with_capacity(entries.len());
        if let Some((key, _)) = entries.iter().find(|(k, _)| !seen.insert(k)) {
            return Err(ValueError::new("substitution key", key.as_str()));
        }
        Ok(Self(entries))
    }

    /// The entries in file order.
    #[must_use]
    pub fn entries(&self) -> &[(Pcre2Pattern, String)] {
        &self.0
    }
}

impl<'de> Deserialize<'de> for Substitutions {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Substitutions;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&RulesMessage::SubstitutionsExpected.to_string())
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Substitutions, A::Error> {
                let mut entries: Vec<(Pcre2Pattern, String)> = Vec::new();
                let mut seen: HashSet<Pcre2Pattern> = HashSet::new();
                while let Some((k, v)) = map.next_entry::<Pcre2Pattern, String>()? {
                    if !seen.insert(k.clone()) {
                        return Err(de::Error::custom(
                            RulesMessage::SubstitutionDuplicate {
                                key: format!("{:?}", k.as_str()),
                            }
                            .to_string(),
                        ));
                    }
                    entries.push((k, v));
                }
                if entries.is_empty() {
                    return Err(de::Error::custom(
                        RulesMessage::SubstitutionsEmpty.to_string(),
                    ));
                }
                Ok(Substitutions(entries))
            }
        }
        deserializer.deserialize_map(V)
    }
}

impl Serialize for Substitutions {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self.0.iter().map(|(k, v)| (k, v)))
    }
}

impl JsonSchema for Substitutions {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Substitutions".into()
    }

    fn inline_schema() -> bool {
        true
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "object",
            "propertyNames": generator.subschema_for::<Pcre2Pattern>(),
            "additionalProperties": {"type": "string"},
            "minProperties": 1,
        })
    }
}

/// A map from a PCRE2 pattern to its replacement. The message names the replacement.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "SubstitutionMatch")]
#[schemars(transform = x_extensions, transform = Kind("substitution"))]
pub struct SubstitutionMatch {
    /// Pattern to replacement.
    pub substitutions: Substitutions,
    /// Match regardless of case.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    #[schemars(extend("default" = true))]
    pub ignore_case: bool,
    /// Report a match written entirely in capitals.
    #[serde(default, skip_serializing_if = "is_false")]
    #[schemars(extend("default" = false))]
    pub match_all_caps: bool,
    #[serde(flatten)]
    #[schemars(skip)]
    ext: Extensions<SubstitutionMatch>,
}

impl SubstitutionMatch {
    /// A substitution match built in code. It does not report a match written entirely in
    /// capitals, the file default.
    #[must_use]
    pub const fn new(substitutions: Substitutions, ignore_case: bool) -> Self {
        Self {
            substitutions,
            ignore_case,
            match_all_caps: false,
            ext: Extensions::new(),
        }
    }
}

/// A counted measurement compared with a threshold. The finding fires when `measured
/// <comparison> threshold` holds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "MetricMatch")]
#[schemars(transform = x_extensions, transform = Kind("metric"))]
#[schemars(extend(
    "if" = {"properties": {"metric": {"const": MetricMatch::PATTERN_DENSITY}}},
    "then" = {"required": ["pattern"]},
    "else" = {"not": {"required": ["pattern"]}}
))]
pub struct MetricMatch {
    /// Metric name. docs/contract/rules.md, section "Reference behavior", lists the metrics
    /// the engine measures. An active rule that names another metric does not run: the
    /// document gets the warning notice `rule-kind-not-implemented`, and the run is incomplete.
    pub metric: MetricName,
    /// The threshold.
    pub threshold: f64,
    /// How the measured value compares with the threshold.
    #[serde(default)]
    pub comparison: Comparison,
    /// What `pattern_per_1000_words` counts: each match of this pattern in the document's
    /// prose, code masked. Only that metric reads it, and that metric needs it. Case matters
    /// unless the pattern sets `(?i)`.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub pattern: Option<Pcre2Pattern>,
    #[serde(flatten)]
    #[schemars(skip)]
    ext: Extensions<MetricMatch>,
}

impl MetricMatch {
    /// The metric that counts the matches of the rule's own `pattern`.
    pub const PATTERN_DENSITY: &'static str = "pattern_per_1000_words";

    /// The check a file's metric passes on read: `pattern_per_1000_words` takes a `pattern`,
    /// and no other metric does.
    fn check(&self) -> Result<(), String> {
        let counts_pattern = self.metric.as_str() == Self::PATTERN_DENSITY;
        if counts_pattern && self.pattern.is_none() {
            return Err(RulesMessage::MetricPatternMissing.to_string());
        }
        if !counts_pattern && self.pattern.is_some() {
            return Err(RulesMessage::MetricPatternUnread.to_string());
        }
        Ok(())
    }
}

/// A block-level shape check implemented by the engine and selected by name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "StructureMatch")]
#[schemars(transform = x_extensions, transform = Kind("structure"))]
pub struct StructureMatch {
    /// The check name.
    pub check: Slug,
    #[serde(flatten)]
    #[schemars(skip)]
    ext: Extensions<StructureMatch>,
}

/// Report text that is not written in the named capitalization style. New in 3.0: 2.x
/// expresses this as a pattern.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "CapitalizationMatch")]
#[schemars(transform = x_extensions, transform = Kind("capitalization"))]
pub struct CapitalizationMatch {
    /// The style. The engine runs only `sentence`. An active rule with another style does not
    /// run: the document gets the warning notice `rule-style-not-implemented`, and the run is
    /// incomplete.
    pub style: CapitalizationStyle,
    /// Words exempt from the style, such as product names.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub allowed_words: Option<UniqueVec<NonEmptyString>>,
    #[serde(flatten)]
    #[schemars(skip)]
    ext: Extensions<CapitalizationMatch>,
}

/// A part-of-speech keyed controlled-vocabulary lookup selected by name (STE rule 1.2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "VocabularyMatch")]
#[schemars(transform = x_extensions, transform = Kind("vocabulary"))]
pub struct VocabularyMatch {
    /// The check name.
    pub check: Slug,
    #[serde(flatten)]
    #[schemars(skip)]
    ext: Extensions<VocabularyMatch>,
}

/// A check no linter can run. Carried so writing and review guidance read one source. Never
/// produces a finding.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "JudgementMatch")]
#[schemars(transform = x_extensions, transform = Kind("judgement"))]
pub struct JudgementMatch {
    /// The question the reviewer must answer. It must be decidable, not a matter of taste.
    pub question: NonEmptyString,
    #[serde(flatten)]
    #[schemars(skip)]
    ext: Extensions<JudgementMatch>,
}

/// The kind of a [`Match`], for filtering rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MatchKind {
    /// `tokens`.
    Tokens,
    /// `pattern`.
    Pattern,
    /// `substitution`.
    Substitution,
    /// `metric`.
    Metric,
    /// `structure`.
    Structure,
    /// `capitalization`.
    Capitalization,
    /// `vocabulary`.
    Vocabulary,
    /// `judgement`.
    Judgement,
}

/// The typed detection payload. match.kind selects the one allowed shape.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Match {
    /// Literal phrases.
    Tokens(TokensMatch),
    /// A PCRE2 pattern.
    Pattern(PatternMatch),
    /// A pattern to replacement map.
    Substitution(SubstitutionMatch),
    /// A counted measurement.
    Metric(MetricMatch),
    /// A block-level check.
    Structure(StructureMatch),
    /// A capitalization style.
    Capitalization(CapitalizationMatch),
    /// A controlled-vocabulary lookup.
    Vocabulary(VocabularyMatch),
    /// A question for a reviewer.
    Judgement(JudgementMatch),
}

/// Each payload is its own `$defs` entry, which names its `kind` tag.
impl JsonSchema for Match {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Match".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "description": "The typed detection payload. match.kind selects the one allowed shape.",
            "x-slopvac-extensible": true,
            "oneOf": [
                generator.subschema_for::<TokensMatch>(),
                generator.subschema_for::<PatternMatch>(),
                generator.subschema_for::<SubstitutionMatch>(),
                generator.subschema_for::<MetricMatch>(),
                generator.subschema_for::<StructureMatch>(),
                generator.subschema_for::<CapitalizationMatch>(),
                generator.subschema_for::<VocabularyMatch>(),
                generator.subschema_for::<JudgementMatch>(),
            ],
        })
    }
}

impl Match {
    /// The kind of this payload.
    #[must_use]
    pub const fn kind(&self) -> MatchKind {
        match self {
            Self::Tokens(_) => MatchKind::Tokens,
            Self::Pattern(_) => MatchKind::Pattern,
            Self::Substitution(_) => MatchKind::Substitution,
            Self::Metric(_) => MatchKind::Metric,
            Self::Structure(_) => MatchKind::Structure,
            Self::Capitalization(_) => MatchKind::Capitalization,
            Self::Vocabulary(_) => MatchKind::Vocabulary,
            Self::Judgement(_) => MatchKind::Judgement,
        }
    }
}

/// Context tags that gate the rule. With only, the rule runs on text that carries at least one
/// listed tag. With skip, it is silent on text that carries any listed tag.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "ContextGateFields")]
#[schemars(rename = "Contexts")]
#[schemars(transform = x_extensions, extend("minProperties" = 1))]
pub struct ContextGate {
    /// Run only on text that carries one of these tags.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub only: Option<UniqueVec<ContextTag>>,
    /// Stay silent on text that carries one of these tags.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skip: Option<UniqueVec<ContextTag>>,
}

/// Context tags that gate the rule. With only, the rule runs on text that carries at least one
/// listed tag. With skip, it is silent on text that carries any listed tag.
#[derive(Deserialize, JsonSchema)]
#[schemars(rename = "Contexts")]
#[schemars(transform = x_extensions, extend("minProperties" = 1))]
struct ContextGateFields {
    #[serde(default, deserialize_with = "present")]
    only: Option<UniqueVec<ContextTag>>,
    #[serde(default, deserialize_with = "present")]
    skip: Option<UniqueVec<ContextTag>>,
    #[serde(flatten)]
    #[schemars(skip)]
    _ext: Extensions<ContextGateFields>,
}

impl TryFrom<ContextGateFields> for ContextGate {
    type Error = String;
    fn try_from(f: ContextGateFields) -> Result<Self, String> {
        let gate = Self {
            only: f.only,
            skip: f.skip,
        };
        gate.check()?;
        Ok(gate)
    }
}

impl ContextGate {
    /// The check a file's `contexts` passes on read: it sets `only` or `skip`.
    fn check(&self) -> Result<(), String> {
        if self.only.is_none() && self.skip.is_none() {
            return Err("contexts must set `only` or `skip`".into());
        }
        Ok(())
    }
}

/// Narrows where the rule is active. An absent key means no restriction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "AppliesToFields")]
#[schemars(rename = "AppliesTo")]
#[schemars(transform = x_extensions, extend("minProperties" = 1))]
pub struct AppliesTo {
    /// Lint modes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modes: Option<UniqueVec<ApplyMode, 1>>,
    /// Genres.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub genres: Option<UniqueVec<GenreId, 1>>,
}

/// Narrows where the rule is active. An absent key means no restriction.
#[derive(Deserialize, JsonSchema)]
#[schemars(rename = "AppliesTo")]
#[schemars(transform = x_extensions, extend("minProperties" = 1))]
struct AppliesToFields {
    #[serde(default, deserialize_with = "present")]
    modes: Option<UniqueVec<ApplyMode, 1>>,
    #[serde(default, deserialize_with = "present")]
    genres: Option<UniqueVec<GenreId, 1>>,
    #[serde(flatten)]
    #[schemars(skip)]
    _ext: Extensions<AppliesToFields>,
}

impl TryFrom<AppliesToFields> for AppliesTo {
    type Error = String;
    fn try_from(f: AppliesToFields) -> Result<Self, String> {
        let applies = Self {
            modes: f.modes,
            genres: f.genres,
        };
        applies.check()?;
        Ok(applies)
    }
}

impl AppliesTo {
    /// The check a file's `applies_to` passes on read: it sets `modes` or `genres`.
    fn check(&self) -> Result<(), String> {
        if self.modes.is_none() && self.genres.is_none() {
            return Err("applies_to must set `modes` or `genres`".into());
        }
        Ok(())
    }
}

/// A named, closed reason a finding may be suppressed. A suppression annotation must cite one
/// by name. With detector, the engine drops the finding itself when the named detector, or the
/// context tag of that name, holds at the match.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "Exception")]
#[schemars(transform = x_extensions)]
pub struct Exception {
    /// The name a suppression annotation cites.
    pub name: Slug,
    /// A detector (or context tag) that drops the finding itself.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub detector: Option<Slug>,
    /// Prose description.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub description: Option<String>,
    #[serde(flatten)]
    #[schemars(skip)]
    ext: Extensions<Exception>,
}

impl Exception {
    /// An exception built in code: a name, and the detector that drops the finding itself.
    #[must_use]
    pub const fn new(name: Slug, detector: Option<Slug>) -> Self {
        Self {
            name,
            detector,
            description: None,
            ext: Extensions::new(),
        }
    }
}

/// Expected finding count, or an inclusive range.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
#[schemars(rename = "Want", inline, transform = crate::schema::exclusive_alternatives)]
pub enum Want {
    /// Exactly this many findings.
    Count(u32),
    /// Between `min` and `max` findings, inclusive.
    Range(WantRange),
}

/// An inclusive finding-count range with at least one bound.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "WantRangeFields")]
#[schemars(rename = "WantRange", inline)]
#[schemars(extend("additionalProperties" = false, "minProperties" = 1))]
pub struct WantRange {
    /// The lower bound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<u32>,
    /// The upper bound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<u32>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "WantRange")]
#[schemars(extend("minProperties" = 1))]
struct WantRangeFields {
    #[serde(default, deserialize_with = "present")]
    min: Option<u32>,
    #[serde(default, deserialize_with = "present")]
    max: Option<u32>,
}

impl TryFrom<WantRangeFields> for WantRange {
    type Error = String;
    fn try_from(f: WantRangeFields) -> Result<Self, String> {
        let range = Self {
            min: f.min,
            max: f.max,
        };
        range.check()?;
        Ok(range)
    }
}

impl WantRange {
    /// The check a file's range passes on read: it sets `min` or `max`.
    fn check(&self) -> Result<(), String> {
        if self.min.is_none() && self.max.is_none() {
            return Err("a range needs `min` or `max`".into());
        }
        Ok(())
    }
}

/// A test case in the style of vale test. The input is linted with only this rule enabled.
/// want counts findings, contains and absent compare against the matched text and message of
/// those findings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "CaseFields")]
#[schemars(rename = "Case")]
#[schemars(transform = x_extensions,
extend(
        "anyOf" = [{"required": ["want"]}, {"required": ["contains"]}, {"required": ["absent"]}]
))]
pub struct Case {
    /// The text to lint with only this rule enabled.
    pub input: String,
    /// The expected finding count.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub want: Option<Want>,
    /// Strings that each appear in the matched text or message of some finding.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contains: Option<Vec<NonEmptyString>>,
    /// Strings that appear in no finding's matched text or message.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub absent: Option<Vec<NonEmptyString>>,
    /// A note for the reader.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// A test case in the style of vale test. The input is linted with only this rule enabled.
/// want counts findings, contains and absent compare against the matched text and message of
/// those findings.
#[derive(Deserialize, JsonSchema)]
#[schemars(rename = "Case")]
#[schemars(transform = x_extensions,
extend(
        "anyOf" = [{"required": ["want"]}, {"required": ["contains"]}, {"required": ["absent"]}]
))]
struct CaseFields {
    input: String,
    /// Expected finding count, or an inclusive range.
    #[serde(default, deserialize_with = "present")]
    want: Option<Want>,
    /// Each string appears in the matched text or message of some finding.
    #[serde(default, deserialize_with = "present")]
    #[schemars(extend("minItems" = 1))]
    contains: Option<Vec<NonEmptyString>>,
    /// No finding has a matched text or message that contains any of these strings.
    #[serde(default, deserialize_with = "present")]
    #[schemars(extend("minItems" = 1))]
    absent: Option<Vec<NonEmptyString>>,
    #[serde(default, deserialize_with = "present")]
    note: Option<String>,
    #[serde(flatten)]
    #[schemars(skip)]
    _ext: Extensions<CaseFields>,
}

impl TryFrom<CaseFields> for Case {
    type Error = String;
    fn try_from(f: CaseFields) -> Result<Self, String> {
        let case = Self {
            input: f.input,
            want: f.want,
            contains: f.contains,
            absent: f.absent,
            note: f.note,
        };
        case.check_lists()?;
        Ok(case)
    }
}

impl Case {
    /// The checks a file's case passes on read: `contains` and `absent` are not empty, and
    /// one of `want`, `contains` and `absent` is set.
    fn check_lists(&self) -> Result<(), String> {
        let empty = |l: &Option<Vec<NonEmptyString>>| l.as_ref().is_some_and(Vec::is_empty);
        if empty(&self.contains) || empty(&self.absent) {
            return Err("`contains` and `absent` need at least one string".into());
        }
        if self.want.is_none() && self.contains.is_none() && self.absent.is_none() {
            return Err("a case needs `want`, `contains` or `absent`".into());
        }
        Ok(())
    }

    /// [`Case::check_lists`] and the range check of `want`.
    fn check(&self) -> Result<(), String> {
        if let Some(Want::Range(range)) = &self.want {
            range.check()?;
        }
        self.check_lists()
    }
}

/// A before and after pair shown in rule documentation. For a mechanical rule the test runner
/// also asserts that bad produces a finding and good produces none.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "Example")]
#[schemars(transform = x_extensions)]
pub struct Example {
    /// Text the rule flags.
    pub bad: String,
    /// The fixed text, which the rule leaves alone.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub good: Option<String>,
    /// A note for the reader.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub note: Option<String>,
    #[serde(flatten)]
    #[schemars(skip)]
    ext: Extensions<Example>,
}

impl Example {
    /// An example built in code: the text the rule flags and the fixed text.
    #[must_use]
    pub const fn new(bad: String, good: Option<String>) -> Self {
        Self {
            bad,
            good,
            note: None,
            ext: Extensions::new(),
        }
    }
}

/// Where the rule's idea comes from, so a reader can argue with it. Not the runtime
/// `RuleProvenance`, which names the plugin that supplied a rule.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "Citation")]
#[schemars(transform = x_extensions)]
pub struct Citation {
    /// The source.
    pub source: NonEmptyString,
    /// Issue-qualified STE rule number such as 9:1.2 or 9:GR-2. A citation only.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub ste_ref: Option<SteRef>,
    /// Orwell reference.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub orwell_ref: Option<String>,
    /// A link.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub url: Option<String>,
    /// A note for the reader.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub note: Option<String>,
    #[serde(flatten)]
    #[schemars(skip)]
    ext: Extensions<Citation>,
}

impl Citation {
    /// A citation built in code, with no Orwell reference and no link.
    #[must_use]
    pub const fn new(
        source: NonEmptyString,
        ste_ref: Option<SteRef>,
        note: Option<String>,
    ) -> Self {
        Self {
            source,
            ste_ref,
            orwell_ref: None,
            url: None,
            note,
            ext: Extensions::new(),
        }
    }
}

fn default_text_type() -> slopvac_text::TextType {
    slopvac_text::TextType::Any
}

/// The schema of `text_type`, shared as `$defs/TextType`. A type that embeds a rule's members
/// in another document names it with `#[schemars(with = "TextTypeSchema")]`.
pub struct TextTypeSchema;

impl JsonSchema for TextTypeSchema {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "TextType".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "description": "Restrict the rule to sentences of one STE text type. any means the \
                rule does not care.",
            "enum": ["any", "procedural", "descriptive", "safety"],
            "default": "any",
        })
    }
}

/// The `allOf` condition of a rule: a judgement rule is a suggestion and declares no
/// exceptions or cases. A document that embeds a rule's members states it again with
/// `extend("allOf" = [judgement_constraints()])`.
#[must_use]
pub fn judgement_constraints() -> serde_json::Value {
    if_then(
        &Value::from(json_schema!({
            "properties": {"match": {"properties": {"kind": {"const": "judgement"}}, "required": ["kind"]}},
            "required": ["match"]
        })),
        &Value::from(json_schema!({
            "properties": {
                "severity": {"const": "suggestion"},
                "exceptions": {"maxItems": 0},
                "cases": {"maxItems": 0}
            }
        })),
    )
}

/// The `allOf` condition of a `diagram-label` rule: only a diagram label check reads the
/// scope, and a label has no blocks and no sentences, so the rule sets no `exclude_blocks` and
/// no `text_type` but `any`. The loader refuses the same rules (`crate::ScopeRefusal`).
fn diagram_label_constraints() -> serde_json::Value {
    if_then(
        &schemars::json_schema!({
            "properties": {"scope": {"const": "diagram-label"}},
            "required": ["scope"]
        })
        .to_value(),
        &schemars::json_schema!({
            "properties": {
                "match": {
                    "properties": {
                        "kind": {"const": "structure"},
                        "check": {"enum": crate::scope::label_checks()}
                    },
                    "required": ["kind", "check"]
                },
                "exclude_blocks": false,
                "text_type": {"const": "any"}
            }
        })
        .to_value(),
    )
}

/// The `allOf` condition of a rule whose structure check is one of `checks`: it states
/// `scope` as `wanted` when `required`, and otherwise may leave it to the `prose` default.
fn check_scope_constraints(checks: &[&str], wanted: &str, required: bool) -> serde_json::Value {
    let then = if required {
        schemars::json_schema!({"properties": {"scope": {"const": wanted}}, "required": ["scope"]})
            .to_value()
    } else {
        schemars::json_schema!({"properties": {"scope": {"const": wanted}}}).to_value()
    };
    if_then(
        &schemars::json_schema!({
            "properties": {
                "match": {
                    "properties": {
                        "kind": {"const": "structure"},
                        "check": {"enum": checks}
                    },
                    "required": ["kind", "check"]
                }
            },
            "required": ["match"]
        })
        .to_value(),
        &then,
    )
}

/// A diagram label check states the `diagram-label` scope.
fn label_check_constraints() -> serde_json::Value {
    check_scope_constraints(&crate::scope::label_checks(), "diagram-label", true)
}

/// A check of the prose beside a diagram has the `prose` scope, written or by default.
fn prose_check_constraints() -> serde_json::Value {
    check_scope_constraints(&crate::scope::prose_checks(), "prose", false)
}

/// A rule of the restatement check weighs whole paragraphs, so it sets no `exclude_blocks`
/// and no `text_type` but `any`. The loader refuses the same rules (`crate::ScopeRefusal`).
fn restatement_constraints() -> serde_json::Value {
    if_then(
        &schemars::json_schema!({
            "properties": {
                "match": {
                    "properties": {
                        "kind": {"const": "structure"},
                        "check": {"const": slopvac_diagrams::Signal::ProseRestatesLabels.check()}
                    },
                    "required": ["kind", "check"]
                }
            },
            "required": ["match"]
        })
        .to_value(),
        &schemars::json_schema!({
            "properties": {
                "exclude_blocks": false,
                "text_type": {"const": "any"}
            }
        })
        .to_value(),
    )
}

/// The default of `scope` and `text_type` is stated once, on the definition each refers to.
fn definition_default(schema: &mut schemars::Schema) {
    if schema.get("$ref").is_some() {
        schema.remove("default");
    }
}

fn default_ai_signal() -> AiSignal {
    AiSignal::None
}

/// One check, as a category file embeds it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "RuleFields")]
#[schemars(rename = "Rule")]
#[schemars(
    transform = x_extensions,
    extend("allOf" = [
        judgement_constraints(),
        diagram_label_constraints(),
        label_check_constraints(),
        prose_check_constraints(),
        restatement_constraints()
    ])
)]
pub struct Rule {
    /// Present only in a standalone rule file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schema_version: Option<SchemaVersion>,
    /// The id inside its category.
    pub id: LocalRuleId,
    /// Short imperative label.
    pub name: NonEmptyString,
    /// Shown on a finding; `{match}` and `{replacement}` interpolate.
    pub message: NonEmptyString,
    /// One sentence on what the rule flags, or on what the reviewer checks for a judgement
    /// rule.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub what: Option<NonEmptyString>,
    /// One or two sentences on what the flagged text costs the reader.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<NonEmptyString>,
    /// The shipped level.
    pub severity: Severity,
    /// The text unit the rule sees.
    pub scope: Scope,
    /// The STE text type the rule is limited to.
    #[schemars(with = "TextTypeSchema")]
    pub text_type: slopvac_text::TextType,
    /// The detection payload.
    #[serde(rename = "match")]
    pub match_: Match,
    /// Block kinds the rule must not look inside.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exclude_blocks: Option<UniqueVec<BlockKind>>,
    /// Context tags that gate the rule.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contexts: Option<ContextGate>,
    /// Where the rule is active.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub applies_to: Option<AppliesTo>,
    /// Named reasons a finding may be suppressed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exceptions: Option<UniqueVec<Exception>>,
    /// Literal strings that never fire.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowlist: Option<UniqueVec<NonEmptyString>>,
    /// Before and after pairs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub examples: Option<Vec<Example>>,
    /// Test cases.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cases: Option<Vec<Case>>,
    /// The rewrite operation, as guidance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
    /// How strongly a hit indicates machine-written text.
    pub ai_signal: AiSignal,
    /// Where `ai_signal` comes from.
    pub ai_signal_source: AiSignalSource,
    /// Where the idea comes from.
    pub citation: Citation,
}

impl Rule {
    /// The examples, or none.
    #[must_use]
    pub fn examples(&self) -> &[Example] {
        self.examples.as_deref().unwrap_or_default()
    }

    /// The test cases, or none.
    #[must_use]
    pub fn cases(&self) -> &[Case] {
        self.cases.as_deref().unwrap_or_default()
    }

    /// The allowlist, or none.
    #[must_use]
    pub fn allowlist(&self) -> &[NonEmptyString] {
        self.allowlist.as_ref().map_or(&[], UniqueVec::as_slice)
    }

    /// The named exceptions, or none.
    #[must_use]
    pub fn exceptions(&self) -> &[Exception] {
        self.exceptions.as_ref().map_or(&[], UniqueVec::as_slice)
    }

    /// The checks a rule file passes on read that the Rust types do not enforce, so a rule
    /// built in code obeys them too. Reading a file runs each one where its value is read, with
    /// the same message; this runs them all on a built rule.
    pub(crate) fn check(&self) -> Result<(), String> {
        check_judgement(
            &self.match_,
            Some(self.severity),
            self.exceptions.as_ref(),
            self.cases.as_deref(),
        )?;
        if let Match::Pattern(pattern) = &self.match_ {
            pattern.check()?;
        }
        if let Match::Metric(metric) = &self.match_ {
            metric.check()?;
        }
        if let Some(contexts) = &self.contexts {
            contexts.check()?;
        }
        if let Some(applies_to) = &self.applies_to {
            applies_to.check()?;
        }
        self.cases().iter().try_for_each(Case::check)
    }
}

/// A judgement rule is a suggestion and declares no exceptions or cases. A file may leave the
/// severity out.
fn check_judgement(
    match_: &Match,
    severity: Option<Severity>,
    exceptions: Option<&UniqueVec<Exception>>,
    cases: Option<&[Case]>,
) -> Result<(), String> {
    if !matches!(match_, Match::Judgement(_)) {
        return Ok(());
    }
    if severity.is_some_and(|s| s != Severity::Suggestion) {
        return Err("a judgement rule's severity must be `suggestion`".into());
    }
    if exceptions.is_some_and(|e| !e.is_empty()) {
        return Err("a judgement rule declares no exceptions".into());
    }
    if cases.is_some_and(|c| !c.is_empty()) {
        return Err("a judgement rule declares no cases".into());
    }
    Ok(())
}

/// A [`Rule`] as read: `severity` may be absent, and a judgement rule then gets `suggestion`.
#[derive(Deserialize, JsonSchema)]
#[schemars(rename = "Rule", description = "")]
#[schemars(
    transform = x_extensions,
    extend("allOf" = [
        judgement_constraints(),
        diagram_label_constraints(),
        label_check_constraints(),
        prose_check_constraints(),
        restatement_constraints()
    ])
)]
struct RuleFields {
    #[serde(default, deserialize_with = "present")]
    schema_version: Option<SchemaVersion>,
    id: LocalRuleId,
    /// Short imperative label.
    name: NonEmptyString,
    /// Shown on a finding. Names the fix, not the violation. {match} and {replacement}
    /// interpolate.
    message: NonEmptyString,
    /// One sentence on what the rule flags, or on what the reviewer checks for a judgement
    /// rule. `slopvac explain` shows it, and so does the page of a core rule. The loader
    /// checks only that it is not empty. The semicolon ban covers this repository's rule data.
    #[serde(default, deserialize_with = "present")]
    what: Option<NonEmptyString>,
    /// One or two sentences on what the flagged text costs the reader. `slopvac explain` shows
    /// it, each finding of the rule carries it in the JSON report, and so does the page of a
    /// core rule. The loader
    /// checks only that it is not empty. The semicolon ban covers this repository's rule data.
    #[serde(default, deserialize_with = "present")]
    why: Option<NonEmptyString>,
    /// The shipped level. A category cap or a profile shift can lower it, never a rule.
    /// Disabling a rule is configuration, so there is no off level.
    #[serde(default, deserialize_with = "present")]
    #[schemars(extend("default" = "warning"))]
    severity: Option<Severity>,
    #[serde(default)]
    #[schemars(transform = definition_default)]
    scope: Scope,
    #[serde(default = "default_text_type")]
    #[schemars(with = "TextTypeSchema", transform = definition_default)]
    text_type: slopvac_text::TextType,
    #[serde(rename = "match")]
    match_: Match,
    #[serde(default, deserialize_with = "present")]
    exclude_blocks: Option<UniqueVec<BlockKind>>,
    #[serde(default, deserialize_with = "present")]
    contexts: Option<ContextGate>,
    #[serde(default, deserialize_with = "present")]
    applies_to: Option<AppliesTo>,
    #[serde(default, deserialize_with = "present")]
    exceptions: Option<UniqueVec<Exception>>,
    /// Literal strings that never fire, even when the match holds.
    #[serde(default, deserialize_with = "present")]
    allowlist: Option<UniqueVec<NonEmptyString>>,
    #[serde(default, deserialize_with = "present")]
    examples: Option<Vec<Example>>,
    #[serde(default, deserialize_with = "present")]
    cases: Option<Vec<Case>>,
    /// The rewrite operation, as guidance.
    #[serde(default, deserialize_with = "present")]
    fix: Option<String>,
    #[serde(default = "default_ai_signal")]
    ai_signal: AiSignal,
    #[serde(default)]
    ai_signal_source: AiSignalSource,
    citation: Citation,
    #[serde(flatten)]
    #[schemars(skip)]
    _ext: Extensions<RuleFields>,
}

impl TryFrom<RuleFields> for Rule {
    type Error = String;
    fn try_from(f: RuleFields) -> Result<Self, String> {
        check_judgement(
            &f.match_,
            f.severity,
            f.exceptions.as_ref(),
            f.cases.as_deref(),
        )?;
        if let Match::Metric(metric) = &f.match_ {
            metric.check()?;
        }
        let judgement = matches!(f.match_, Match::Judgement(_));
        let severity = f.severity.unwrap_or(if judgement {
            Severity::Suggestion
        } else {
            Severity::Warning
        });
        Ok(Self {
            schema_version: f.schema_version,
            id: f.id,
            name: f.name,
            message: f.message,
            what: f.what,
            why: f.why,
            severity,
            scope: f.scope,
            text_type: f.text_type,
            match_: f.match_,
            exclude_blocks: f.exclude_blocks,
            contexts: f.contexts,
            applies_to: f.applies_to,
            exceptions: f.exceptions,
            allowlist: f.allowlist,
            examples: f.examples,
            cases: f.cases,
            fix: f.fix,
            ai_signal: f.ai_signal,
            ai_signal_source: f.ai_signal_source,
            citation: f.citation,
        })
    }
}

/// A standalone rule file: a [`Rule`] that also carries `schema_version`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Rule", into = "Rule")]
pub struct RuleFile(Rule);

impl RuleFile {
    /// The rule.
    #[must_use]
    pub fn rule(&self) -> &Rule {
        &self.0
    }

    /// Take the rule, without its `schema_version`.
    #[must_use]
    pub fn into_rule(self) -> Rule {
        Rule {
            schema_version: None,
            ..self.0
        }
    }
}

impl TryFrom<Rule> for RuleFile {
    type Error = String;
    fn try_from(rule: Rule) -> Result<Self, String> {
        if rule.schema_version.is_some() {
            Ok(Self(rule))
        } else {
            Err("missing field `schema_version`".into())
        }
    }
}

impl From<RuleFile> for Rule {
    fn from(file: RuleFile) -> Self {
        file.0
    }
}

impl JsonSchema for RuleFile {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "RuleFile".into()
    }

    /// The embedded rule shape, by reference, plus a required `schema_version`.
    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let mut schema = generator.subschema_for::<Rule>();
        schema.insert("required".into(), Value::from(["schema_version"]));
        schema
    }
}

fn default_weight() -> Weight {
    Weight::ONE
}

/// A group of rules, and the unit users enable, disable and score by. One category per file.
/// Rule ids are unique within the category. Semantics are specified in docs/contract/rules.md.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "Category")]
#[schemars(transform = x_extensions)]
pub struct Category {
    /// Always 3.
    pub schema_version: SchemaVersion,
    /// Category id. The qualified rule id is `<plugin>:<category>.<rule>`.
    pub id: CategoryId,
    /// Display title.
    pub title: NonEmptyString,
    /// What the category covers.
    pub description: NonEmptyString,
    /// Contribution to the overall score before any config override.
    #[serde(default = "default_weight")]
    pub weight: Weight,
    /// Density budget per profile, keyed by profile name. Absent means no budget.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(transform = crate::schema::property_names)]
    pub max_per_100_words: Option<BTreeMap<ProfileName, Density>>,
    /// Genres this category suits.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub recommended_for: Option<UniqueVec<GenreId>>,
    /// The rules.
    pub rules: Vec<Rule>,
    #[serde(flatten)]
    #[schemars(skip)]
    ext: Extensions<Category>,
}

impl Category {
    /// A category built in code, at weight 1 with no budget and no genres. Set the public
    /// `weight`, `max_per_100_words` and `recommended_for` fields to change those.
    #[must_use]
    pub const fn new(
        id: CategoryId,
        title: NonEmptyString,
        description: NonEmptyString,
        rules: Vec<Rule>,
    ) -> Self {
        Self {
            schema_version: SchemaVersion,
            id,
            title,
            description,
            weight: Weight::ONE,
            max_per_100_words: None,
            recommended_for: None,
            rules,
            ext: Extensions::new(),
        }
    }
}
