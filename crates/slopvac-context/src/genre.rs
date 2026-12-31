//! Genres as data: the `genre` artifact of `schemas/v3/genre.schema.json`, specified in
//! `docs/contract/plugins.md`, section 4. This module holds the definitions, a registry with
//! an `extends` chain, detection with reasons, and resolution of the genre for one document.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;

use globset::{GlobBuilder, GlobMatcher};
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::Deserialize;
use serde::de::{self, Visitor};
use slopvac_config::{
    BUDGET_MINIMUM, BUDGET_NONE, FilesError, FilesMatcher, RULE_LEVELS, has_min_length, is_ref,
    is_rule_key,
};
use slopvac_model::is_slug;

use crate::messages::ContextMessage;
use crate::schema::{
    DEFAULT_MIN_SCORE, DEFAULT_WEIGHT, EXCLUSIVE_MINIMUM, Extensions, GENRE_SCHEMA_VERSION,
    MAPPING_TAGS, MIN_SIGNALS, NUMBER_TAGS, check_schema_version, plain_name_enum, present,
    unit_variant, untagged, untagged_by,
};
use crate::{BlockKind, DocumentView, Error, Pattern, PatternBudget, normalize_path};

/// The level a rule or category reports at (`RuleLevel` in `config.schema.json`). It is the
/// level that `slopvac-config` declares, so the genre reader and the config and style readers
/// share one list of names.
///
/// It deserializes from the plain name: `severity: error`. The genre reader refuses the
/// one-entry map form `{"error": null}` (YAML `{error: ~}`) with an error that names the plain
/// form, as the config reader and both schemas do.
pub use slopvac_config::Level as RuleLevel;

/// Strictness profile that the genre selects when no other layer sets one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "lowercase")]
#[schemars(inline)]
pub enum Profile {
    /// Strict.
    Strict,
    /// Normal.
    Normal,
    /// Relaxed.
    Relaxed,
}

plain_name_enum!(Profile, [Strict => "strict", Normal => "normal", Relaxed => "relaxed"]);

impl Profile {
    /// The profile name as written in data files.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Strict => "strict",
            Self::Normal => "normal",
            Self::Relaxed => "relaxed",
        }
    }
}

/// A density budget: a number, or `none` to clear a budget from a lower layer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Budget {
    /// Findings per 100 words, at least 0.
    Limit(f64),
    /// No budget.
    None(NoBudget),
}

/// What both budget readers name as the expected value.
fn number_or_budget_none() -> String {
    ContextMessage::NumberOrBudgetNone { none: BUDGET_NONE }.to_string()
}

/// A budget as the node reads, before its tag is checked.
struct AnyBudget(Budget);

impl<'de> Deserialize<'de> for AnyBudget {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl serde::de::Visitor<'_> for V {
            type Value = Budget;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&number_or_budget_none())
            }

            fn visit_f64<E: serde::de::Error>(self, v: f64) -> Result<Budget, E> {
                Ok(Budget::Limit(v))
            }

            #[allow(
                clippy::cast_precision_loss,
                reason = "a budget is a small count; serde reads a whole number as f64 the same way"
            )]
            fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Budget, E> {
                Ok(Budget::Limit(v as f64))
            }

            #[allow(
                clippy::cast_precision_loss,
                reason = "a budget is a small count; serde reads a whole number as f64 the same way"
            )]
            fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Budget, E> {
                Ok(Budget::Limit(v as f64))
            }

            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Budget, E> {
                if v == BUDGET_NONE {
                    Ok(Budget::None(NoBudget::None))
                } else {
                    Err(E::invalid_value(serde::de::Unexpected::Str(v), &self))
                }
            }
        }
        d.deserialize_any(V).map(AnyBudget)
    }
}

/// A number, or `none` as a string; the one-entry map form and any other tag are refused.
impl<'de> Deserialize<'de> for Budget {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let expected = number_or_budget_none();
        untagged(d, NUMBER_TAGS, &expected.as_str()).map(|AnyBudget(budget)| budget)
    }
}

/// The string `none`, spelled as `slopvac_config::BUDGET_NONE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoBudget {
    /// The only accepted string.
    None,
}

impl<'de> Deserialize<'de> for NoBudget {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        unit_variant(d, &[BUDGET_NONE], |name| {
            (name == BUDGET_NONE).then_some(NoBudget::None)
        })
    }
}

/// Read a level through `unit_variant` and `Level`'s own spellings, so a genre file checks the
/// YAML node the way every other enum field does.
fn level<'de, D: serde::Deserializer<'de>>(d: D) -> Result<RuleLevel, D::Error> {
    unit_variant(d, RULE_LEVELS, find_level)
}

fn find_level(name: &str) -> Option<RuleLevel> {
    RuleLevel::ALL.into_iter().find(|l| l.as_str() == name)
}

/// The level of a name the caller has read, or the refusal that [`level`] gives.
fn named_level<E: de::Error>(name: &str) -> Result<RuleLevel, E> {
    find_level(name).ok_or_else(|| E::unknown_variant(name, RULE_LEVELS))
}

/// `deserialize_with` for an optional level: absent is `None`, and a present `null` is an error.
fn present_level<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<RuleLevel>, D::Error> {
    level(d).map(Some)
}

/// `deserialize_with` for a map of levels.
fn level_map<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<BTreeMap<String, RuleLevel>, D::Error> {
    struct Named(RuleLevel);

    impl<'de> Deserialize<'de> for Named {
        fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            level(d).map(Named)
        }
    }

    let named = BTreeMap::<String, Named>::deserialize(d)?;
    Ok(named.into_iter().map(|(k, Named(l))| (k, l)).collect())
}

/// The table form of `CategorySettings`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct CategoryTable {
    /// Level of the category.
    #[serde(default, deserialize_with = "present_level")]
    pub severity: Option<RuleLevel>,
    /// Lowest level that a winning category level rises to. A rule that a `rules` entry or no
    /// layer names keeps its own level.
    #[serde(default, deserialize_with = "present_level")]
    pub minimum_severity: Option<RuleLevel>,
    /// Density budget.
    #[serde(default, deserialize_with = "present")]
    pub max_per_100_words: Option<Budget>,
    /// Multiplier on the category's share of the score.
    #[serde(default, deserialize_with = "present")]
    pub weight: Option<f64>,
    #[serde(flatten)]
    _extensions: Extensions,
}

/// Per-category dials. A bare level stands for `{ severity = <level> }`.
#[derive(Debug, Clone)]
pub enum CategorySettings {
    /// A bare level.
    Level(RuleLevel),
    /// A table of dials.
    Table(CategoryTable),
}

/// Category settings as the node reads, before its tag is checked.
struct Settings(CategorySettings);

impl<'de> Deserialize<'de> for Settings {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = CategorySettings;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&ContextMessage::CategorySettingsExpected.to_string())
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<CategorySettings, E> {
                named_level(v).map(CategorySettings::Level)
            }

            fn visit_map<A: de::MapAccess<'de>>(
                self,
                map: A,
            ) -> Result<CategorySettings, A::Error> {
                CategoryTable::deserialize(de::value::MapAccessDeserializer::new(map))
                    .map(CategorySettings::Table)
            }
        }
        d.deserialize_any(V).map(Settings)
    }
}

/// A bare level or a table. A bare `off` reads as the boolean `false` when the parser is asked
/// for any value, so it is refused as a boolean; write `"off"` or `severity: off`.
impl<'de> Deserialize<'de> for CategorySettings {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        // The mapping tag is a table's alone, so the check reads which arm the node took.
        let expected = ContextMessage::CategorySettingsExpected.to_string();
        untagged_by(d, settings_tags, &expected.as_str()).map(|Settings(settings)| settings)
    }
}

/// The tags, besides the string tags, that the node of `settings` may carry.
fn settings_tags(settings: &Settings) -> &'static [&'static str] {
    match settings.0 {
        CategorySettings::Level(_) => &[],
        CategorySettings::Table(_) => MAPPING_TAGS,
    }
}

impl CategorySettings {
    fn as_table(&self) -> CategoryTable {
        match self {
            Self::Level(l) => CategoryTable {
                severity: Some(*l),
                ..CategoryTable::default()
            },
            Self::Table(t) => t.clone(),
        }
    }
}

impl CategoryTable {
    /// Set every dial that `over` sets.
    fn patch(&mut self, over: &CategoryTable) {
        self.severity = over.severity.or(self.severity);
        self.minimum_severity = over.minimum_severity.or(self.minimum_severity);
        self.max_per_100_words = over.max_per_100_words.or(self.max_per_100_words);
        self.weight = over.weight.or(self.weight);
    }
}

/// Which text a detection signal reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignalKind {
    /// A glob over the project-relative path.
    Path,
    /// A front matter key with an optional exact value.
    FrontMatter,
    /// A PCRE2 pattern over heading text.
    Heading,
    /// A PCRE2 pattern over the body.
    Text,
}

/// The spelling of every kind. The reader, the schema's list of kinds and its per-kind
/// conditions all read [`SignalKind::as_str`], so a kind has one spelling.
pub(crate) const SIGNAL_KIND_NAMES: [&str; 4] = [
    SignalKind::Path.as_str(),
    SignalKind::FrontMatter.as_str(),
    SignalKind::Heading.as_str(),
    SignalKind::Text.as_str(),
];

impl SignalKind {
    /// Every kind, in the order of [`SIGNAL_KIND_NAMES`].
    const ALL: [Self; 4] = [Self::Path, Self::FrontMatter, Self::Heading, Self::Text];
}

impl<'de> Deserialize<'de> for SignalKind {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        unit_variant(d, &SIGNAL_KIND_NAMES, |name| {
            Self::ALL.into_iter().find(|kind| kind.as_str() == name)
        })
    }
}

impl JsonSchema for SignalKind {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "SignalKind".into()
    }

    fn inline_schema() -> bool {
        true
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "description": "Which text a detection signal reads.",
            "enum": SIGNAL_KIND_NAMES,
        })
    }
}

impl SignalKind {
    /// The kind as written in data files. This is the one spelling of each kind.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Path => "path",
            Self::FrontMatter => "front-matter",
            Self::Heading => "heading",
            Self::Text => "text",
        }
    }
}

/// A front matter value that a signal compares with.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum Scalar {
    /// A boolean.
    Bool(bool),
    /// A whole number.
    Int(i64),
    /// A fractional number.
    Float(f64),
    /// A string.
    Str(String),
}

impl Scalar {
    /// The text a front matter value is compared as: `true`, `42`, `1.5`, or the string.
    ///
    /// Signals compile their expected value through this, and the engine renders the
    /// scalars of a document's front matter through it, so both sides compare one text.
    #[must_use]
    pub fn to_text(&self) -> String {
        match self {
            Self::Bool(b) => b.to_string(),
            Self::Int(i) => i.to_string(),
            Self::Float(f) => f.to_string(),
            Self::Str(s) => s.clone(),
        }
    }
}

/// One detection signal. `kind` selects which other field applies.
#[derive(Debug, Clone, Deserialize)]
pub struct Signal {
    /// Signal kind.
    pub kind: SignalKind,
    /// Score added when the signal matches. Defaults to 1.
    #[serde(default = "default_weight")]
    pub weight: f64,
    /// `path`: glob over the path.
    #[serde(default, deserialize_with = "present")]
    pub glob: Option<String>,
    /// `front-matter`: key name.
    #[serde(default, deserialize_with = "present")]
    pub key: Option<String>,
    /// `front-matter`: exact value; absent means the key only has to exist.
    #[serde(default, deserialize_with = "present")]
    pub equals: Option<Scalar>,
    /// `heading` and `text`: PCRE2 pattern.
    #[serde(default, deserialize_with = "present")]
    pub pattern: Option<String>,
    #[serde(flatten)]
    _extensions: Extensions,
}

fn default_weight() -> f64 {
    f64::from(DEFAULT_WEIGHT)
}

fn default_min_score() -> f64 {
    f64::from(DEFAULT_MIN_SCORE)
}

/// Signals that suggest the genre. A document scores the sum of the weights of the signals
/// that match. The genre is a candidate when the score reaches `min_score`.
#[derive(Debug, Clone, Deserialize)]
pub struct Detect {
    /// Score a genre needs to be a candidate. Defaults to 1.
    #[serde(default = "default_min_score")]
    pub min_score: f64,
    /// Detection signals, at least one.
    pub signals: Vec<Signal>,
    #[serde(flatten)]
    _extensions: Extensions,
}

/// A genre definition as written in a plugin file.
#[derive(Debug, Clone, Deserialize)]
pub struct GenreSpec {
    /// Must be 3.
    pub schema_version: u32,
    /// Genre id, `^[a-z][a-z0-9-]*$`.
    pub id: String,
    /// Display title.
    #[serde(default, deserialize_with = "present")]
    pub title: Option<String>,
    /// What the genre is for.
    #[serde(default, deserialize_with = "present")]
    pub description: Option<String>,
    /// Typical documents, for people.
    #[serde(default, deserialize_with = "present")]
    pub surfaces: Option<String>,
    /// Genres this one builds on, lowest first. Their settings apply below this genre's.
    #[serde(default)]
    pub extends: Vec<String>,
    /// Strictness profile that the genre selects when no other layer sets one.
    #[serde(default, deserialize_with = "present")]
    pub profile: Option<Profile>,
    /// Detection. A genre without it is never detected.
    #[serde(default, deserialize_with = "present")]
    pub detect: Option<Detect>,
    /// Styles the genre activates, in order.
    #[serde(default)]
    pub styles: Vec<String>,
    /// Context tags that every document of the genre carries.
    #[serde(default)]
    pub contexts: Vec<String>,
    /// Settings per category name.
    #[serde(default)]
    pub categories: BTreeMap<String, CategorySettings>,
    /// Level per rule name.
    #[serde(default, deserialize_with = "level_map")]
    pub rules: BTreeMap<String, RuleLevel>,
    #[serde(flatten)]
    _extensions: Extensions,
}

impl GenreSpec {
    /// Parse one genre from YAML.
    pub fn from_yaml(text: &str) -> Result<Self, Error> {
        serde_saphyr::from_str(text).map_err(Error::Yaml)
    }

    /// Check the rules that the schema states beyond field types.
    pub fn validate(&self) -> Result<(), Error> {
        let id = &self.id;
        let fail = |reason: ContextMessage| {
            Error::Parse(
                ContextMessage::GenreInvalid {
                    genre: id.clone(),
                    reason: reason.to_string(),
                }
                .to_string(),
            )
        };
        check_schema_version(
            &format!("genre `{id}`"),
            self.schema_version,
            GENRE_SCHEMA_VERSION,
        )?;
        if !is_slug(id) {
            return Err(fail(ContextMessage::GenreIdNotSlug));
        }
        for (what, text) in [
            ("title", &self.title),
            ("description", &self.description),
            ("surfaces", &self.surfaces),
        ] {
            if text.as_deref().is_some_and(|t| !has_min_length(t)) {
                return Err(fail(ContextMessage::GenreFieldEmpty {
                    what: what.to_string(),
                }));
            }
        }
        let mut seen = BTreeSet::new();
        for r in &self.extends {
            if !is_ref(r) {
                return Err(fail(ContextMessage::GenreExtendsEntryInvalid {
                    entry: r.clone(),
                }));
            }
            if !seen.insert(r) {
                return Err(fail(ContextMessage::GenreExtendsRepeats {
                    entry: r.clone(),
                }));
            }
        }
        if let Some(r) = self.styles.iter().find(|r| !is_ref(r)) {
            return Err(fail(ContextMessage::GenreStylesEntryInvalid {
                entry: r.clone(),
            }));
        }
        let mut tags = BTreeSet::new();
        for c in &self.contexts {
            if !is_slug(c) {
                return Err(fail(ContextMessage::GenreContextsEntryInvalid {
                    entry: c.clone(),
                }));
            }
            if !tags.insert(c) {
                return Err(fail(ContextMessage::GenreContextsRepeats {
                    entry: c.clone(),
                }));
            }
        }
        let mut keys = self.categories.keys().chain(self.rules.keys());
        if let Some(k) = keys.find(|k| !is_rule_key(k)) {
            return Err(fail(ContextMessage::GenreKeyInvalid { key: k.clone() }));
        }
        for c in self.categories.values() {
            if let CategorySettings::Table(t) = c
                && (matches!(t.max_per_100_words, Some(Budget::Limit(n)) if !at_least_zero(n))
                    || t.weight.is_some_and(|w| !at_least_zero(w)))
            {
                return Err(fail(ContextMessage::GenreBudgetNegative));
            }
        }
        if let Some(d) = &self.detect {
            d.validate(id)?;
        }
        Ok(())
    }
}

impl Detect {
    fn validate(&self, genre: &str) -> Result<(), Error> {
        let fail = |reason: ContextMessage| {
            Error::Parse(
                ContextMessage::GenreInvalid {
                    genre: genre.to_string(),
                    reason: reason.to_string(),
                }
                .to_string(),
            )
        };
        if !above_zero(self.min_score) {
            return Err(fail(ContextMessage::GenreMinScoreZero));
        }
        if self.signals.len() < MIN_SIGNALS {
            return Err(fail(ContextMessage::GenreSignalsMissing));
        }
        for s in &self.signals {
            if !above_zero(s.weight) {
                return Err(fail(ContextMessage::GenreSignalWeightZero));
            }
            let (own, others) = s.fields();
            if !own {
                return Err(fail(ContextMessage::GenreSignalFieldMissing {
                    kind: s.kind.as_str().to_string(),
                }));
            }
            if let Some(name) = others {
                return Err(fail(ContextMessage::GenreSignalFieldUnexpected {
                    kind: s.kind.as_str().to_string(),
                    name: name.to_string(),
                }));
            }
            if [&s.glob, &s.key, &s.pattern]
                .into_iter()
                .flatten()
                .any(|s| !has_min_length(s))
            {
                return Err(fail(ContextMessage::GenreSignalFieldEmpty));
            }
        }
        Ok(())
    }
}

/// A finite number of at least the budget minimum, which config and the schema share. NaN and
/// infinity fail, as does anything below it.
fn at_least_zero(n: f64) -> bool {
    n.is_finite() && n >= f64::from(BUDGET_MINIMUM)
}

/// A finite number above the exclusive minimum (`exclusiveMinimum` in the schema).
fn above_zero(n: f64) -> bool {
    n.is_finite() && n > f64::from(EXCLUSIVE_MINIMUM)
}

/// What one group of signal kinds takes. A kind needs one field and accepts that field and the
/// ones in `takes`; any other field of the four is refused. The reader and the schema's
/// per-kind conditions both read [`SIGNAL_RULES`].
pub(crate) struct SignalRule {
    /// The kinds this row covers.
    pub(crate) kinds: &'static [SignalKind],
    /// The field that the kind needs.
    pub(crate) needs: &'static str,
    /// Every field that the kind accepts, `needs` included.
    pub(crate) takes: &'static [&'static str],
}

/// The fields that depend on the signal kind, in the order the schema lists them.
pub(crate) const SIGNAL_FIELDS: [&str; 4] = ["glob", "key", "equals", "pattern"];

/// The row of each signal kind.
pub(crate) const SIGNAL_RULES: &[SignalRule] = &[
    SignalRule {
        kinds: &[SignalKind::Path],
        needs: "glob",
        takes: &["glob"],
    },
    SignalRule {
        kinds: &[SignalKind::FrontMatter],
        needs: "key",
        takes: &["key", "equals"],
    },
    SignalRule {
        kinds: &[SignalKind::Heading, SignalKind::Text],
        needs: "pattern",
        takes: &["pattern"],
    },
];

impl Signal {
    /// Whether the field that the kind needs is set, and the first field it does not take.
    fn fields(&self) -> (bool, Option<&'static str>) {
        let set = [
            self.glob.is_some(),
            self.key.is_some(),
            self.equals.is_some(),
            self.pattern.is_some(),
        ];
        let Some(rule) = SIGNAL_RULES.iter().find(|r| r.kinds.contains(&self.kind)) else {
            return (false, None);
        };
        let fields: Vec<(&str, bool)> = SIGNAL_FIELDS.into_iter().zip(set).collect();
        let has_required = fields.iter().any(|(n, on)| *n == rule.needs && *on);
        let stray = fields
            .iter()
            .find(|(n, on)| *on && !rule.takes.contains(n))
            .map(|(n, _)| *n);
        (has_required, stray)
    }
}

/// Parse a YAML list of genre definitions.
pub fn parse_genres(yaml: &str) -> Result<Vec<GenreSpec>, Error> {
    serde_saphyr::from_str(yaml).map_err(Error::Yaml)
}

#[derive(Clone)]
struct CompiledSignal {
    matcher: Matcher,
    weight: f64,
}

#[derive(Clone)]
enum Matcher {
    Heading(Pattern),
    Text(Pattern),
    Path(GlobMatcher),
    FrontMatter(String, Option<String>),
}

#[derive(Clone)]
struct Genre {
    spec: GenreSpec,
    /// The plugin that supplies the genre, when the registry was built from plugins.
    plugin: Option<String>,
    /// The registry key: `<plugin>:<genre>` for a plugin genre, the bare id otherwise.
    key: String,
    min_score: f64,
    signals: Vec<CompiledSignal>,
}

/// Why a genre was chosen, or how well a candidate scored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reason {
    /// Kebab-case signal name, as in the lint report.
    pub signal: String,
    /// What matched.
    pub detail: String,
}

/// How the genre was chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GenreSource {
    /// Front matter or a config assignment.
    Explicit,
    /// Detection signals.
    Detected,
    /// The fallback genre.
    Default,
}

/// The genre applied to one document.
#[derive(Debug, Clone, PartialEq)]
pub struct GenreResult {
    /// Genre id.
    pub id: String,
    /// How it was chosen.
    pub source: GenreSource,
    /// Signals behind the choice.
    pub reasons: Vec<Reason>,
    /// Detection score for every concrete genre, best first.
    pub scores: Vec<(String, f64)>,
    /// The genre a `[[genres]]` block assigns, when front matter chose another one. Its
    /// contexts still apply: contexts from a path or the config are additive.
    pub assigned: Option<String>,
}

/// A `[[genres]]` block reduced to what assignment needs.
#[derive(Debug, Clone)]
pub struct GenreAssignment {
    /// Globs relative to the config directory.
    pub files: Vec<String>,
    /// Genre id.
    pub genre: String,
}

/// Inputs to [`GenreRegistry::resolve`] besides the document.
#[derive(Debug, Clone, Default)]
pub struct ResolveOptions<'a> {
    /// `[[genres]]` blocks in file order. The last matching block wins.
    pub assignments: &'a [GenreAssignment],
    /// Path relative to the config directory, for glob matching. Defaults to the document path.
    pub relative_path: Option<&'a str>,
    /// Where the genre a document declares for itself comes from.
    pub declared: DeclaredGenre<'a>,
}

/// Where [`GenreRegistry::resolve`] takes the genre that a document declares for itself.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum DeclaredGenre<'a> {
    /// The `genre` field of the document's versioned `slopvac:` block
    /// ([`DocumentView::slopvac_block`]). A top-level `genre` key is ordinary data. This reads
    /// no project policy; a host that has one passes the checked genre as `Given`.
    #[default]
    FromFrontMatter,
    /// A genre the host has already read, validated and checked against the project policy,
    /// or none. The document's own front matter is not consulted.
    Given(Option<&'a str>),
}

/// Validated set of genres.
pub struct GenreRegistry {
    genres: Vec<Genre>,
    default: String,
    /// Context tags the host declares in code, on top of the `contexts` of the genre files,
    /// see [`GenreRegistry::with_contexts`].
    contexts: BTreeMap<String, Vec<String>>,
    /// The plugin that every genre of a registry built by [`GenreRegistry::new`] belongs to, when
    /// the caller says so with [`GenreRegistry::in_plugin`]. Only that name qualifies a reference.
    label: Option<String>,
}

impl GenreRegistry {
    /// Name the plugin that supplies every genre of this registry, so that `<plugin>:<genre>`
    /// references to it resolve. A registry built by [`GenreRegistry::new`] has no plugin name until
    /// then, and no qualified reference resolves in it.
    pub fn in_plugin(mut self, plugin: &str) -> Result<Self, Error> {
        if !is_slug(plugin) {
            return Err(Error::Parse(
                ContextMessage::PluginIdInvalid {
                    plugin: plugin.to_string(),
                }
                .to_string(),
            ));
        }
        self.label = Some(plugin.to_string());
        Ok(self)
    }

    /// Validate and compile `specs`. `default` is the fallback genre id.
    pub fn new(specs: Vec<GenreSpec>, default: &str) -> Result<Self, Error> {
        let mut seen = BTreeSet::new();
        for s in &specs {
            s.validate()?;
            if !seen.insert(s.id.clone()) {
                return Err(Error::Parse(
                    ContextMessage::GenreDefinedTwice {
                        genre: s.id.clone(),
                    }
                    .to_string(),
                ));
            }
        }
        for s in &specs {
            if let Some(p) = s.extends.iter().find(|r| !seen.contains(ref_name(r))) {
                return Err(Error::Parse(
                    ContextMessage::GenreExtendsUnknown {
                        genre: s.id.clone(),
                        parent: p.clone(),
                    }
                    .to_string(),
                ));
            }
        }
        let genres = specs
            .into_iter()
            .map(compile)
            .collect::<Result<Vec<_>, _>>()?;
        let reg = Self {
            genres,
            default: default.to_string(),
            contexts: BTreeMap::new(),
            label: None,
        };
        for g in &reg.genres {
            reg.chain(&g.spec.id)?;
        }
        match reg.get(default) {
            Some(_) => Ok(reg),
            None => Err(Error::UnknownGenre(default.to_string())),
        }
    }

    /// Validate and compile the genres of several plugins, each given as `(plugin, spec)`.
    ///
    /// Every genre has the qualified key `<plugin>:<genre>`. Two plugins may define the same bare
    /// id: a bare reference then resolves only when one genre claims it ([`GenreRegistry::claims`]
    /// lists the qualified ids that do). A bare `extends` entry names a genre of the same plugin
    /// first. `default` is a qualified or bare key.
    pub fn from_plugins(specs: Vec<(String, GenreSpec)>, default: &str) -> Result<Self, Error> {
        Self::keyed(specs, default, None)
    }

    /// Like [`GenreRegistry::from_plugins`], with the genres of the plugin `bare` under their bare
    /// ids: a run reports a built-in genre as `reference` and a plugin's as `acme:reference`.
    /// A bare reference still needs exactly one genre to claim it, except where a key is
    /// that bare id, so the registry's own keys always resolve. The default genre is stored
    /// under its key.
    pub fn from_plugins_with_bare(
        specs: Vec<(String, GenreSpec)>,
        default: &str,
        bare: &str,
    ) -> Result<Self, Error> {
        Self::keyed(specs, default, Some(bare))
    }

    fn keyed(
        specs: Vec<(String, GenreSpec)>,
        default: &str,
        bare: Option<&str>,
    ) -> Result<Self, Error> {
        let genres = specs
            .into_iter()
            .map(|(plugin, spec)| {
                compile_checked(plugin, spec, &mut crate::pattern::Unlimited).map(|g| g.0)
            })
            .collect::<Result<Vec<_>, _>>()?;
        Self::assemble(genres, default, bare)
    }

    /// Like [`GenreRegistry::from_plugins_with_bare`], over genres that a plugin load compiled
    /// already, such as under its run budget with [`GenreSpec::compile_within`]. Detection
    /// ties follow the order of `genres`.
    pub fn from_compiled_with_bare(
        genres: Vec<CompiledGenre>,
        default: &str,
        bare: &str,
    ) -> Result<Self, Error> {
        Self::assemble(
            genres.into_iter().map(|g| g.0).collect(),
            default,
            Some(bare),
        )
    }

    fn assemble(genres: Vec<Genre>, default: &str, bare: Option<&str>) -> Result<Self, Error> {
        let mut seen = BTreeSet::new();
        let mut keyed = Vec::with_capacity(genres.len());
        for mut genre in genres {
            let plugin = genre.plugin.clone().unwrap_or_default();
            if !seen.insert((plugin.clone(), genre.spec.id.clone())) {
                return Err(Error::Parse(
                    ContextMessage::GenreDefinedTwiceInPlugin {
                        genre: genre.spec.id.clone(),
                        plugin,
                    }
                    .to_string(),
                ));
            }
            if bare == Some(plugin.as_str()) {
                genre.key.clone_from(&genre.spec.id);
            }
            keyed.push(genre);
        }
        let genres = keyed;
        let mut reg = Self {
            genres,
            default: default.to_string(),
            contexts: BTreeMap::new(),
            label: None,
        };
        for g in &reg.genres {
            if let Some(p) = g
                .spec
                .extends
                .iter()
                .find(|r| reg.find(g.plugin.as_deref(), r).is_none())
            {
                return Err(Error::Parse(
                    ContextMessage::GenreExtendsUnknown {
                        genre: g.key.clone(),
                        parent: p.clone(),
                    }
                    .to_string(),
                ));
            }
            reg.chain_genres(g.plugin.as_deref(), &g.key)?;
        }
        let key = match reg.get(default) {
            Some(g) => g.key.clone(),
            None => return Err(Error::UnknownGenre(default.to_string())),
        };
        if bare.is_some() {
            reg.default = key;
        }
        Ok(reg)
    }

    /// The key of the genre that `reference` names, as [`GenreRegistry::ids`] lists it and a
    /// lint report shows it. `None` when no genre, or more than one, answers to it.
    #[must_use]
    pub fn key(&self, reference: &str) -> Option<&str> {
        self.get(reference).map(|g| g.key.as_str())
    }

    /// The qualified keys of every genre whose bare id is `bare`, in definition order. More
    /// than one means a bare reference to it is ambiguous.
    #[must_use]
    pub fn claims(&self, bare: &str) -> Vec<String> {
        self.genres
            .iter()
            .filter(|g| g.spec.id == bare)
            .map(|g| g.key.clone())
            .collect()
    }

    /// Declare more context tags for a genre than its file lists. Documents of the genre, and of genres that extend
    /// it, carry the tags for the whole document (see `DeclaredContextTagger`).
    pub fn with_contexts(mut self, genre: &str, tags: &[&str]) -> Result<Self, Error> {
        let key = self
            .get(genre)
            .ok_or_else(|| Error::UnknownGenre(genre.to_string()))?
            .key
            .clone();
        if let Some(t) = tags.iter().find(|t| !is_slug(t)) {
            return Err(Error::Parse(
                ContextMessage::GenreContextTagInvalid {
                    genre: genre.to_string(),
                    tag: t.to_string(),
                }
                .to_string(),
            ));
        }
        // The tags belong to the resolved genre, so a qualified and a bare reference agree.
        self.contexts
            .insert(key, tags.iter().map(|t| (*t).to_string()).collect());
        Ok(self)
    }

    fn get(&self, id: &str) -> Option<&Genre> {
        self.find(None, id)
    }

    /// Resolve a reference. `<plugin>:<genre>` names one genre of that plugin exactly (the `Ref`
    /// form of `config.schema.json`), and never falls back to a bare claim, in any registry. A
    /// registry that no plugin built (`GenreRegistry::new`) knows its plugin only through
    /// [`GenreRegistry::in_plugin`], and resolves no qualified reference without it. A bare name
    /// prefers a genre of the plugin `from`, then needs exactly one genre with that id.
    fn find(&self, from: Option<&str>, r: &str) -> Option<&Genre> {
        let unique = |name: &str| {
            let mut same = self.genres.iter().filter(|g| g.spec.id == name);
            match (same.next(), same.next()) {
                (Some(g), None) => Some(g),
                _ => None,
            }
        };
        if let Some((plugin, name)) = r.rsplit_once(':') {
            if self.genres.iter().all(|g| g.plugin.is_none()) {
                return (self.label.as_deref() == Some(plugin))
                    .then(|| unique(name))
                    .flatten();
            }
            return self
                .genres
                .iter()
                .find(|g| g.plugin.as_deref() == Some(plugin) && g.spec.id == name);
        }
        from.and_then(|plugin| {
            self.genres
                .iter()
                .find(|g| g.plugin.as_deref() == Some(plugin) && g.spec.id == r)
        })
        .or_else(|| self.genres.iter().find(|g| g.key == r))
        .or_else(|| unique(r))
    }

    /// Genre ids in definition order.
    #[must_use]
    pub fn ids(&self) -> Vec<&str> {
        self.genres.iter().map(|g| g.key.as_str()).collect()
    }

    /// The definition of one genre.
    #[must_use]
    pub fn spec(&self, id: &str) -> Option<&GenreSpec> {
        self.get(id).map(|g| &g.spec)
    }

    /// The genre and everything it extends, lowest first and the genre itself last. A
    /// genre that several paths reach appears once, at its first position.
    pub fn chain(&self, id: &str) -> Result<Vec<&GenreSpec>, Error> {
        Ok(self
            .chain_genres(None, id)?
            .into_iter()
            .map(|g| &g.spec)
            .collect())
    }

    /// The keys of the genre and everything it extends, in the order of [`Self::chain`]. A
    /// plugin genre has its qualified key, so a bare key names a core genre only.
    pub fn chain_keys(&self, id: &str) -> Result<Vec<&str>, Error> {
        Ok(self
            .chain_genres(None, id)?
            .into_iter()
            .map(|g| g.key.as_str())
            .collect())
    }

    fn chain_genres(&self, from: Option<&str>, id: &str) -> Result<Vec<&Genre>, Error> {
        let mut out = Vec::new();
        self.visit(from, id, &mut Vec::new(), &mut out)?;
        Ok(out)
    }

    fn visit<'a>(
        &'a self,
        from: Option<&str>,
        id: &str,
        path: &mut Vec<String>,
        out: &mut Vec<&'a Genre>,
    ) -> Result<(), Error> {
        let g = self
            .find(from, id)
            .ok_or_else(|| Error::UnknownGenre(id.to_string()))?;
        if path.contains(&g.key) {
            return Err(Error::Parse(
                ContextMessage::GenreExtendsCycle {
                    genre: g.spec.id.clone(),
                }
                .to_string(),
            ));
        }
        if out.iter().any(|s| s.key == g.key) {
            return Ok(());
        }
        path.push(g.key.clone());
        for parent in &g.spec.extends {
            self.visit(g.plugin.as_deref(), parent, path, out)?;
        }
        path.pop();
        out.push(g);
        Ok(())
    }

    /// Level per rule for a genre. Later genres in the chain win over earlier ones.
    pub fn rules(&self, id: &str) -> Result<BTreeMap<String, RuleLevel>, Error> {
        let mut out = BTreeMap::new();
        for s in self.chain(id)? {
            out.extend(s.rules.iter().map(|(k, v)| (k.clone(), *v)));
        }
        Ok(out)
    }

    /// Settings per category for a genre. A map merges by key, and a later genre in the
    /// chain patches an earlier one's entry dial by dial (`docs/contract/config.md`,
    /// section 1.2). A bare level counts as `severity`.
    pub fn categories(&self, id: &str) -> Result<BTreeMap<String, CategoryTable>, Error> {
        let mut out: BTreeMap<String, CategoryTable> = BTreeMap::new();
        for s in self.chain(id)? {
            for (k, v) in &s.categories {
                out.entry(k.clone()).or_default().patch(&v.as_table());
            }
        }
        Ok(out)
    }

    /// Every context tag the registry declares for any genre, from the genre files and from
    /// [`GenreRegistry::with_contexts`], sorted and without duplicates.
    pub fn declared_context_tags(&self) -> Result<Vec<String>, Error> {
        let mut tags = std::collections::BTreeSet::new();
        for id in self.ids() {
            tags.extend(self.contexts(id)?);
        }
        Ok(tags.into_iter().collect())
    }

    /// Declared context tags for a genre, lowest first, without duplicates.
    pub fn contexts(&self, id: &str) -> Result<Vec<String>, Error> {
        let mut out: Vec<String> = Vec::new();
        for g in self.chain_genres(None, id)? {
            for c in g
                .spec
                .contexts
                .iter()
                .chain(self.contexts.get(&g.key).into_iter().flatten())
            {
                if !out.contains(c) {
                    out.push(c.clone());
                }
            }
        }
        Ok(out)
    }

    /// Profile from the nearest genre in the chain that sets one.
    pub fn profile(&self, id: &str) -> Result<Option<Profile>, Error> {
        Ok(self.chain(id)?.iter().rev().find_map(|s| s.profile))
    }

    /// Choose the genre for a document: front matter, then a config assignment, then
    /// detection, then the default.
    pub fn resolve(
        &self,
        doc: &dyn DocumentView,
        opts: &ResolveOptions<'_>,
    ) -> Result<GenreResult, Error> {
        // Assignments match the path as given, like the config stack does; only the path
        // signals below read a normalized copy.
        let native = opts.relative_path.unwrap_or_else(|| doc.path());
        let rel = normalize_path(native);
        let rel = rel.as_str();
        let candidates = self.score(doc, rel)?;
        let mut scores: Vec<(String, f64)> = candidates
            .iter()
            .map(|(g, s, _)| (g.key.clone(), *s))
            .collect();
        scores.sort_by(|a, b| b.1.total_cmp(&a.1));
        let explicit = |id: &str, signal: &str, detail: String| -> Result<GenreResult, Error> {
            let found = self
                .get(id)
                .ok_or_else(|| Error::UnknownGenre(id.to_string()))?;
            Ok(GenreResult {
                id: found.key.clone(),
                source: GenreSource::Explicit,
                reasons: vec![Reason {
                    signal: signal.to_string(),
                    detail,
                }],
                scores: scores.clone(),
                assigned: None,
            })
        };
        let declared = match opts.declared {
            DeclaredGenre::FromFrontMatter => doc.slopvac_block("genre"),
            DeclaredGenre::Given(id) => id,
        };
        let mut assigned = None;
        for (i, a) in opts.assignments.iter().enumerate() {
            if files_match(&a.files, native)? {
                assigned = Some((i, a));
            }
        }
        if let Some(id) = declared {
            // Front matter picks the genre, but a path or config assignment keeps its
            // contexts and stays on record as a reason.
            // The value is document content (policies.md, section 1.7): the error names the
            // key and the document, never the value.
            if self.get(id).is_none() {
                return Err(Error::UnknownDeclaredGenre {
                    path: doc.path().to_string(),
                });
            }
            let mut result = explicit(
                id,
                "front-matter",
                ContextMessage::ReasonFrontMatter { id: id.to_string() }.to_string(),
            )?;
            let key = |name: &str| self.key(name).map(str::to_owned);
            if let Some((i, a)) = assigned.filter(|(_, a)| key(&a.genre) != Some(result.id.clone()))
            {
                result.reasons.push(Reason {
                    signal: "path-glob".to_string(),
                    detail: ContextMessage::ReasonPathGlob {
                        index: i,
                        rel: rel.to_string(),
                    }
                    .to_string(),
                });
                result.assigned = Some(key(&a.genre).unwrap_or_else(|| a.genre.clone()));
            }
            return Ok(result);
        }
        if let Some((i, a)) = assigned {
            return explicit(
                &a.genre,
                "path-glob",
                ContextMessage::ReasonPathGlob {
                    index: i,
                    rel: rel.to_string(),
                }
                .to_string(),
            );
        }
        let mut best: Option<&(&Genre, f64, Vec<Reason>)> = None;
        // plugins.md section 4: a tie goes to the genre listed last in the config, then to the
        // lexically smaller qualified id. The registry holds the genres in the order the
        // host registered them, which is the order the config lists its plugins and genre
        // files, so a later position is a genre listed later. Positions are unique, so a tie
        // always resolves on the first rule; the id rule would only apply to two genres at
        // one position, and `new` rejects a repeated id. `>=` lets the later candidate win.
        for c in candidates.iter().filter(|(g, s, _)| g.is_candidate(*s)) {
            if best.is_none_or(|b| c.1 >= b.1) {
                best = Some(c);
            }
        }
        if let Some((g, _, reasons)) = best {
            return Ok(GenreResult {
                id: g.key.clone(),
                source: GenreSource::Detected,
                reasons: reasons.clone(),
                scores,
                assigned: None,
            });
        }
        Ok(GenreResult {
            id: self.default.clone(),
            source: GenreSource::Default,
            reasons: vec![Reason {
                signal: "default".to_string(),
                detail: format!("no genre reached its threshold; using `{}`", self.default),
            }],
            scores,
            assigned: None,
        })
    }

    /// Genres that extend `parent` and reach their detection threshold on this document,
    /// best first. Two or more entries mean the page mixes content types, which the
    /// mixed-type judgement rule asks a reviewer to split.
    pub fn mixed_types(
        &self,
        doc: &dyn DocumentView,
        parent: &str,
    ) -> Result<Vec<(String, f64)>, Error> {
        let mut out = Vec::new();
        let rel = normalize_path(doc.path());
        for (g, score, _) in self.score(doc, &rel)? {
            let below_parent = match self.get(parent) {
                Some(p) => {
                    g.key != p.key
                        && self
                            .chain_genres(g.plugin.as_deref(), &g.key)?
                            .iter()
                            .any(|x| x.key == p.key)
                }
                None => false,
            };
            if below_parent && g.is_candidate(score) {
                out.push((g.key.clone(), score));
            }
        }
        out.sort_by(|a, b| b.1.total_cmp(&a.1));
        Ok(out)
    }

    /// Score every genre that has detection signals. `rel` is the normalized path that
    /// `path` signals match.
    fn score<'a>(&'a self, doc: &dyn DocumentView, rel: &str) -> Result<Vec<Candidate<'a>>, Error> {
        let blocks = doc.blocks();
        let headings: Vec<&str> = blocks
            .iter()
            .filter(|b| b.kind == BlockKind::Heading)
            .map(|b| b.text)
            .collect();
        let body = blocks.iter().map(|b| b.text).collect::<Vec<_>>().join("\n");
        let mut out = Vec::new();
        for g in self.genres.iter().filter(|g| !g.signals.is_empty()) {
            let mut total = 0.0;
            let mut reasons = Vec::new();
            for s in &g.signals {
                let hit = match &s.matcher {
                    Matcher::Heading(p) => {
                        let mut found = None;
                        for h in &headings {
                            if p.is_match(h)? {
                                found = Some(("heading", format!("heading `{h}`")));
                                break;
                            }
                        }
                        found
                    }
                    Matcher::Text(p) => p
                        .find(&body)?
                        .map(|m| ("text", format!("text `{}`", lossy(&body, m)))),
                    Matcher::Path(glob) => glob
                        .is_match(rel)
                        .then(|| ("path", format!("path `{}`", doc.path()))),
                    Matcher::FrontMatter(k, want) => match doc.front_matter(k) {
                        Some(v) if want.as_deref().is_none_or(|w| w == v) => {
                            Some(("front-matter", format!("`{k}: {v}`")))
                        }
                        _ => None,
                    },
                };
                if let Some((signal, detail)) = hit {
                    total += s.weight;
                    reasons.push(Reason {
                        signal: signal.to_string(),
                        detail: format!("{detail} (+{})", s.weight),
                    });
                }
            }
            out.push((g, total, reasons));
        }
        Ok(out)
    }
}

impl Genre {
    /// A genre with detection signals is a candidate when its score reaches `min_score`.
    fn is_candidate(&self, score: f64) -> bool {
        !self.signals.is_empty() && score >= self.min_score
    }
}

/// The matched bytes as text. A pattern such as `\C` can end a match inside a character.
fn lossy(text: &str, range: std::ops::Range<usize>) -> std::borrow::Cow<'_, str> {
    String::from_utf8_lossy(text.as_bytes().get(range).unwrap_or_default())
}

/// The genre name in a `Ref`. A registry holds one set of genres, so the plugin prefix of a
/// qualified `<plugin>:<name>` only names where the genre came from.
fn ref_name(r: &str) -> &str {
    r.rsplit_once(':').map_or(r, |(_, name)| name)
}

type Candidate<'a> = (&'a Genre, f64, Vec<Reason>);

/// Whether a `files` list matches a path relative to the config directory. The config crate
/// owns the matching, so a `[[genres]]` block selects the same files here and in the config
/// stack.
fn files_match(patterns: &[String], native: &str) -> Result<bool, Error> {
    let matcher = FilesMatcher::new(patterns, Path::new("")).map_err(|e| match e {
        FilesError::Pattern { pattern, source } => Error::Glob { pattern, source },
        FilesError::Set(source) => Error::GlobSet(source),
    })?;
    Ok(matcher.is_match(Path::new(native)))
}

fn compile(spec: GenreSpec) -> Result<Genre, Error> {
    compile_in(None, spec, &mut crate::pattern::Unlimited)
}

/// A genre of a plugin with its signal patterns compiled, ready for
/// [`GenreRegistry::from_compiled_with_bare`].
#[derive(Clone)]
pub struct CompiledGenre(Genre);

impl fmt::Debug for CompiledGenre {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("CompiledGenre").field(&self.0.key).finish()
    }
}

impl GenreSpec {
    /// Validate this genre of plugin `plugin` and compile its heading and text signal patterns
    /// under `budget`, so the first pattern that crosses the budget stops the compile.
    ///
    /// # Errors
    /// The genre's validation error, a plugin id that is not a slug, a pattern that does not
    /// compile, or the stop of `budget`, which keeps the reason.
    pub fn compile_within(
        self,
        plugin: &str,
        budget: &mut dyn PatternBudget,
    ) -> Result<CompiledGenre, Error> {
        compile_checked(plugin.to_owned(), self, budget)
    }
}

fn compile_checked(
    plugin: String,
    spec: GenreSpec,
    budget: &mut dyn PatternBudget,
) -> Result<CompiledGenre, Error> {
    spec.validate()?;
    if !is_slug(&plugin) {
        return Err(Error::Parse(
            ContextMessage::PluginIdInvalid {
                plugin: plugin.clone(),
            }
            .to_string(),
        ));
    }
    compile_in(Some(plugin), spec, budget).map(CompiledGenre)
}

fn compile_in(
    plugin: Option<String>,
    spec: GenreSpec,
    budget: &mut dyn PatternBudget,
) -> Result<Genre, Error> {
    let mut signals = Vec::new();
    let mut min_score = 0.0;
    if let Some(d) = &spec.detect {
        min_score = d.min_score;
        for s in &d.signals {
            let field = |v: &Option<String>| v.clone().unwrap_or_default();
            if matches!(s.kind, SignalKind::Heading | SignalKind::Text) {
                crate::pattern::check_authored(&field(&s.pattern))?;
            }
            let matcher = match s.kind {
                SignalKind::Heading => {
                    Matcher::Heading(Pattern::new_charged(&field(&s.pattern), true, budget)?)
                }
                SignalKind::Text => {
                    Matcher::Text(Pattern::new_charged(&field(&s.pattern), true, budget)?)
                }
                SignalKind::Path => {
                    let glob = field(&s.glob);
                    let g = GlobBuilder::new(&glob)
                        .case_insensitive(true)
                        .literal_separator(true)
                        .build()
                        .map_err(|source| Error::SignalGlob {
                            genre: spec.id.clone(),
                            glob: glob.clone(),
                            source,
                        })?;
                    Matcher::Path(g.compile_matcher())
                }
                SignalKind::FrontMatter => {
                    Matcher::FrontMatter(field(&s.key), s.equals.as_ref().map(Scalar::to_text))
                }
            };
            signals.push(CompiledSignal {
                matcher,
                weight: s.weight,
            });
        }
    }
    let key = plugin
        .as_ref()
        .map_or_else(|| spec.id.clone(), |p| format!("{p}:{}", spec.id));
    Ok(Genre {
        spec,
        plugin,
        key,
        min_score,
        signals,
    })
}
