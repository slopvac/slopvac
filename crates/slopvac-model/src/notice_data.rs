//! The typed `data` of the notices that name their keys.
//!
//! A notice carries its details as a JSON object. This module gives each shape that the
//! engine writes a type, so the keys and their value types are fixed in one place and the
//! published `lint-report.schema.json` declares them per notice code.

use std::num::NonZeroUsize;

use schemars::{JsonSchema, Schema, json_schema};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::NoticeError;
use crate::report::Count;
use crate::schema::{absent_not_null, if_then};
use crate::values::present;
use crate::whole::{present_whole, whole};

const RULE_KIND_NOT_IMPLEMENTED: &str = "rule-kind-not-implemented";
const RULE_STYLE_NOT_IMPLEMENTED: &str = "rule-style-not-implemented";
const COMMENT_RULES_NOT_RUN: &str = "comment-rules-not-run";
const COMMENT_RULE_NAMED_NOT_RUN: &str = "comment-rule-named-not-run";
const CASES_RULE_UNCHECKED: &str = "cases-rule-unchecked";
const EXTRACT_UNSUPPORTED: &str = "extract-unsupported";
const EXTRACT_BUDGET: &str = "extract-budget";
const RULES_BUDGET_EXCEEDED: &str = "rules-budget-exceeded";
const DIAGRAM_UNCHECKED: &str = "diagram-unchecked";
const CONTEXT_BUDGET_EXCEEDED: &str = "context-budget-exceeded";
const CONFIG_BUDGET_EXCEEDED: &str = "config-budget-exceeded";
const CONFIG_UNKNOWN_RULE: &str = "config-unknown-rule";
const CONFIG_RENAMED_RULE: &str = "config-renamed-rule";
const REVIEW_MODEL_SAME: &str = "review-model-same";
const REVIEW_MODEL_REPORTED_MISMATCH: &str = "review-model-reported-mismatch";
const PLUGIN_CONTENT_NOT_APPLIED: &str = "plugin-content-not-applied";
const PLUGIN_SETTING_IGNORED: &str = "plugin-setting-ignored";
const PLUGIN_ENV_NESTED_IGNORED: &str = "plugin-env-nested-ignored";
const TERM_EXEMPTION_REFUSED: &str = "term-exemption-refused";
const INPUT_UNSUPPORTED: &str = "input-unsupported";

/// Notice codes whose `data` is a [`RulesNoticeData`].
const RULES_CODES: &[&str] = &[
    RULE_KIND_NOT_IMPLEMENTED,
    RULE_STYLE_NOT_IMPLEMENTED,
    COMMENT_RULES_NOT_RUN,
    COMMENT_RULE_NAMED_NOT_RUN,
    CASES_RULE_UNCHECKED,
];

/// Notice codes whose `data` is an [`UnsupportedNoticeData`].
const UNSUPPORTED_CODES: &[&str] = &[EXTRACT_UNSUPPORTED];

/// Notice codes whose `data` is a [`DiagramUncheckedNoticeData`].
const DIAGRAM_UNCHECKED_CODES: &[&str] = &[DIAGRAM_UNCHECKED];

/// Notice codes whose `data` is a [`BudgetNoticeData`].
const BUDGET_CODES: &[&str] = &[EXTRACT_BUDGET, RULES_BUDGET_EXCEEDED];

/// Notice codes whose `data` is a [`PathBudgetNoticeData`].
const PATH_BUDGET_CODES: &[&str] = &[CONTEXT_BUDGET_EXCEEDED, CONFIG_BUDGET_EXCEEDED];

/// Notice codes whose `data` is an [`UnknownRuleNoticeData`].
const UNKNOWN_RULE_CODES: &[&str] = &[CONFIG_UNKNOWN_RULE];

/// Notice codes whose `data` is a [`RenamedRuleNoticeData`].
const RENAMED_RULE_CODES: &[&str] = &[CONFIG_RENAMED_RULE];

/// Notice codes whose `data` is a [`ModelSameNoticeData`].
const MODEL_SAME_CODES: &[&str] = &[REVIEW_MODEL_SAME];

/// Notice codes whose `data` is a [`ModelMismatchNoticeData`].
const MODEL_MISMATCH_CODES: &[&str] = &[REVIEW_MODEL_REPORTED_MISMATCH];

/// Notice codes whose `data` is a [`PluginContentNotAppliedNoticeData`].
const CONTENT_NOT_APPLIED_CODES: &[&str] = &[PLUGIN_CONTENT_NOT_APPLIED];

/// Notice codes whose `data` is a [`PluginSettingIgnoredNoticeData`].
const SETTING_IGNORED_CODES: &[&str] = &[PLUGIN_SETTING_IGNORED];

/// Notice codes whose `data` is a [`PluginEnvNestedIgnoredNoticeData`].
const ENV_NESTED_IGNORED_CODES: &[&str] = &[PLUGIN_ENV_NESTED_IGNORED];

/// Notice codes whose `data` is a [`TermsNoticeData`].
const TERMS_CODES: &[&str] = &[TERM_EXEMPTION_REFUSED];

/// The declared terms a notice is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct TermsNoticeData {
    /// The spellings the notice names, each once, trimmed and sorted.
    pub terms: Vec<String>,
}

/// Notice codes whose `data` is an [`InputUnsupportedNoticeData`].
const INPUT_UNSUPPORTED_CODES: &[&str] = &[INPUT_UNSUPPORTED];

/// The format of a whole input that the host sends to no extractor: a binary format id of
/// plugin-protocol.md section 5.5.1, or a format that slopvac recognises and does not read.
/// The serialized name is the format id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum InputFormat {
    /// Word document.
    Docx,
    /// Word document with macros.
    Docm,
    /// Word template.
    Dotx,
    /// Word template with macros.
    Dotm,
    /// `PowerPoint` presentation.
    Pptx,
    /// `PowerPoint` presentation with macros.
    Pptm,
    /// `PowerPoint` slide show.
    Ppsx,
    /// `PowerPoint` slide show with macros.
    Ppsm,
    /// `PowerPoint` template.
    Potx,
    /// `PowerPoint` template with macros.
    Potm,
    /// Excel workbook.
    Xlsx,
    /// Excel workbook with macros.
    Xlsm,
    /// Excel template.
    Xltx,
    /// Excel template with macros.
    Xltm,
    /// `OpenDocument` text, including its template form.
    Odt,
    /// `OpenDocument` presentation, including its template form.
    Odp,
    /// `OpenDocument` spreadsheet, including its template form.
    Ods,
    /// PNG with an embedded draw.io source.
    DrawioPng,
    /// PNG with an embedded Excalidraw source.
    ExcalidrawPng,
    /// PNG with an embedded `PlantUML` source.
    PlantumlPng,
    /// EPUB, which slopvac does not read.
    Epub,
    /// PDF, which slopvac does not read.
    Pdf,
}

impl InputFormat {
    /// Every format, in the order of plugin-protocol.md section 5.5.1, then `epub` and `pdf`.
    pub const ALL: &'static [Self] = &[
        Self::Docx,
        Self::Docm,
        Self::Dotx,
        Self::Dotm,
        Self::Pptx,
        Self::Pptm,
        Self::Ppsx,
        Self::Ppsm,
        Self::Potx,
        Self::Potm,
        Self::Xlsx,
        Self::Xlsm,
        Self::Xltx,
        Self::Xltm,
        Self::Odt,
        Self::Odp,
        Self::Ods,
        Self::DrawioPng,
        Self::ExcalidrawPng,
        Self::PlantumlPng,
        Self::Epub,
        Self::Pdf,
    ];

    /// The format id, such as `docx`, `drawio-png` or `epub`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Docx => "docx",
            Self::Docm => "docm",
            Self::Dotx => "dotx",
            Self::Dotm => "dotm",
            Self::Pptx => "pptx",
            Self::Pptm => "pptm",
            Self::Ppsx => "ppsx",
            Self::Ppsm => "ppsm",
            Self::Potx => "potx",
            Self::Potm => "potm",
            Self::Xlsx => "xlsx",
            Self::Xlsm => "xlsm",
            Self::Xltx => "xltx",
            Self::Xltm => "xltm",
            Self::Odt => "odt",
            Self::Odp => "odp",
            Self::Ods => "ods",
            Self::DrawioPng => "drawio-png",
            Self::ExcalidrawPng => "excalidraw-png",
            Self::PlantumlPng => "plantuml-png",
            Self::Epub => "epub",
            Self::Pdf => "pdf",
        }
    }

    /// The format with this id, or `None` for an id outside the list.
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|f| f.as_str() == id)
    }
}

/// A whole input that the user named in a format that no extractor reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct InputUnsupportedNoticeData {
    /// The detected format.
    pub format: InputFormat,
}

/// A key that a synced plugin's genre or style sets but may not set, which the run drops.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct PluginSettingIgnoredNoticeData {
    /// The id of the plugin whose genre or style sets the key.
    pub plugin: String,
    /// The `categories` or `rules` key, qualified to the plugin that it names, or a global key
    /// such as `terms.allow` or `profile`.
    pub key: String,
}

/// A nested config whose `[[plugins]]` entries list environment variables, which only the
/// run's root config grants, so those entries were ignored and any launch of its plugins uses
/// the baseline alone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct PluginEnvNestedIgnoredNoticeData {
    /// The nested config file as the report shows it: relative to the project root, or
    /// `<external>/<name>` outside it.
    pub config: String,
    /// The ids of the plugins whose entries in that file list variables, in list order.
    pub plugins: Vec<String>,
}

/// The rules a notice is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct RulesNoticeData {
    /// Ids of the rules the notice names, in the order the notice lists them.
    pub rules: Vec<String>,
}

/// The input that no extractor reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct UnsupportedNoticeData {
    /// Path of the document that holds the unsupported content.
    pub document: String,
    /// What was skipped: the diagram format, or, for content that a binary extractor skipped
    /// inside a container, the name of the container member, such as `word/embeddings/oleObject1.bin`.
    pub kind: String,
}

/// The diagram that no diagram rule read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DiagramUncheckedNoticeData {
    /// The diagram's format, as one of the diagram formats that `extract-unsupported`'s `kind` lists.
    pub kind: String,
    /// One-based line of the opening fence. Absent for a diagram file.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_whole"
    )]
    #[schemars(transform = absent_not_null)]
    pub line: Option<NonZeroUsize>,
}

/// The cap that stopped an extraction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BudgetNoticeData {
    /// Name of the cap that was reached.
    pub budget: String,
    /// Value of the cap: a count, or a number of bytes, as the cap name says.
    #[serde(deserialize_with = "whole")]
    #[schemars(with = "Count")]
    pub limit: u64,
}

/// A budget that stopped work at a path, such as a document or a config file.
///
/// A sibling of `BudgetNoticeData`: an extraction budget never names a path, and a budget
/// code that dropped its path must not match the schema.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct PathBudgetNoticeData {
    /// Name of the budget that was passed. The list of names grows in 3.x.
    pub budget: String,
    /// Limit of the budget, in the unit that policies.md, section 1.9, gives for it.
    #[serde(deserialize_with = "whole")]
    #[schemars(with = "Count")]
    pub limit: u64,
    /// The document or config file at which the budget tripped, as the report shows it:
    /// relative to the root, `<external>/<file name>` outside it, or `<stdin>`.
    pub path: String,
}

/// A rule id that 3.0 renamed, read as the id it became.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct RenamedRuleNoticeData {
    /// The old id as the config, directive or command line wrote it, qualified or bare.
    pub rule: String,
    /// The qualified id the old id became.
    pub renamed_to: String,
    /// One-based line of the key. Absent without a line.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_whole"
    )]
    #[schemars(transform = absent_not_null)]
    pub line: Option<NonZeroUsize>,
    /// One-based column of the key. Absent without a column.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_whole"
    )]
    #[schemars(transform = absent_not_null)]
    pub column: Option<NonZeroUsize>,
}

/// A rule id that a config layer names and no rule has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct UnknownRuleNoticeData {
    /// The id as the config wrote it, qualified or bare.
    pub rule: String,
    /// One-based line of the key. Absent without a line.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_whole"
    )]
    #[schemars(transform = absent_not_null)]
    pub line: Option<NonZeroUsize>,
    /// One-based column of the key. Absent without a column.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_whole"
    )]
    #[schemars(transform = absent_not_null)]
    pub column: Option<NonZeroUsize>,
}

/// What a review payload item is.
///
/// The review plan's payload items and the `items` of the review notices share this list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(inline)]
#[non_exhaustive]
pub enum ItemRole {
    /// A sentence the revision changed.
    Changed,
    /// A sentence the revision added.
    Added,
    /// An original sentence the revision dropped.
    Dropped,
    /// The whole original document.
    OriginalDocument,
    /// The whole revised document.
    RevisedDocument,
}

impl ItemRole {
    /// Every role, in the order the schema lists them.
    pub const ALL: &'static [Self] = &[
        Self::Changed,
        Self::Added,
        Self::Dropped,
        Self::OriginalDocument,
        Self::RevisedDocument,
    ];

    /// The name the role has on the wire.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Changed => "changed",
            Self::Added => "added",
            Self::Dropped => "dropped",
            Self::OriginalDocument => "original_document",
            Self::RevisedDocument => "revised_document",
        }
    }
}

/// A kind of file that a synced plugin provides and a lint run does not apply.
// The order of the variants is the order a notice lists them in, which `Ord` follows. The note
// is a comment so it stays out of the published schema.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
#[schemars(inline)]
#[non_exhaustive]
pub enum PluginContentKind {
    /// A style file.
    Style,
    /// A genre file.
    Genre,
    /// A terms file.
    Terms,
    /// A declarative tagger file.
    Tagger,
    /// A word blocklist file.
    Blocklist,
}

impl PluginContentKind {
    /// Every kind, in the order a notice lists them.
    pub const ALL: &'static [Self] = &[
        Self::Style,
        Self::Genre,
        Self::Terms,
        Self::Tagger,
        Self::Blocklist,
    ];

    /// The name the kind has on the wire and in the notice text.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Style => "style",
            Self::Genre => "genre",
            Self::Terms => "terms",
            Self::Tagger => "tagger",
            Self::Blocklist => "blocklist",
        }
    }
}

// `Ord` and the serde names both come from the declaration of `PluginContentKind`. `ALL` must
// list the variants in that order, so the schema of `kinds`, built from `ALL`, takes the order
// that the reader checks with `Ord`. The build fails when the two differ.
const _: () = {
    let mut at = 0;
    while at < PluginContentKind::ALL.len() {
        assert!(
            PluginContentKind::ALL[at] as usize == at,
            "PluginContentKind::ALL lists the kinds in their declaration order"
        );
        at += 1;
    }
};

/// A synced plugin whose files of some kinds the run does not apply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[non_exhaustive]
pub struct PluginContentNotAppliedNoticeData {
    /// The plugin id.
    pub plugin: String,
    /// The kinds of file that the plugin provides and the run does not apply, each once, in
    /// the order `style`, `genre`, `terms`, `tagger`, `blocklist`.
    #[schemars(transform = ordered_kinds)]
    kinds: Vec<PluginContentKind>,
}

/// `kinds` takes exactly what the reader takes: one of the ordered non-empty subsets of
/// [`PluginContentKind::ALL`], each written with the kinds' serde names. The subsets are listed
/// shortest first, then in the order of `Ord`.
fn ordered_kinds(schema: &mut Schema) {
    let all = PluginContentKind::ALL;
    let mut subsets: Vec<Vec<PluginContentKind>> = (1..1_usize << all.len())
        .map(|mask| {
            all.iter()
                .enumerate()
                .filter(|(at, _)| mask & (1 << at) != 0)
                .map(|(_, kind)| *kind)
                .collect()
        })
        .collect();
    subsets.sort_by(|a, b| a.len().cmp(&b.len()).then_with(|| a.cmp(b)));
    #[expect(
        clippy::expect_used,
        reason = "a list of lists of unit variants always serializes"
    )]
    let subsets = serde_json::to_value(subsets).expect("the kind subsets serialize");
    schema.insert("enum".into(), subsets);
}

/// The wire shape of [`PluginContentNotAppliedNoticeData`], before its `kinds` rule is checked.
#[derive(Deserialize)]
struct ContentNotAppliedFields {
    plugin: String,
    kinds: Vec<PluginContentKind>,
}

/// Reads [`ContentNotAppliedFields`] from a map only, as the schema requires an object. The
/// visitor has no `visit_seq`, so a positional array is refused, and the derived field struct
/// still skips an unknown field as `IgnoredAny`, without buffering it.
struct ContentNotAppliedVisitor;

impl<'de> serde::de::Visitor<'de> for ContentNotAppliedVisitor {
    type Value = ContentNotAppliedFields;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a map with `plugin` and `kinds`")
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        ContentNotAppliedFields::deserialize(serde::de::value::MapAccessDeserializer::new(map))
    }
}

impl<'de> Deserialize<'de> for PluginContentNotAppliedNoticeData {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let wire = deserializer.deserialize_map(ContentNotAppliedVisitor)?;
        // Each kind once and in order is the same as each kind after the one before it.
        let ordered = wire.kinds.windows(2).all(|pair| pair[0] < pair[1]);
        if wire.kinds.is_empty() || !ordered {
            return Err(serde::de::Error::custom(NoticeError::DataShape(
                PLUGIN_CONTENT_NOT_APPLIED.to_owned(),
            )));
        }
        Ok(Self {
            plugin: wire.plugin,
            kinds: wire.kinds,
        })
    }
}

impl PluginContentNotAppliedNoticeData {
    /// The data of plugin `plugin`, which provides files of `kinds` that the run does not
    /// apply. The data lists the kinds each once, in the order of [`PluginContentKind::ALL`],
    /// whatever order `kinds` gives them in.
    ///
    /// Returns `None` when `kinds` is empty: a plugin that provides none of the kinds has no
    /// notice, and the data always holds at least one kind.
    #[must_use]
    pub fn new(
        plugin: impl Into<String>,
        kinds: impl IntoIterator<Item = PluginContentKind>,
    ) -> Option<Self> {
        let mut kinds: Vec<PluginContentKind> = kinds.into_iter().collect();
        kinds.sort_unstable();
        kinds.dedup();
        if kinds.is_empty() {
            return None;
        }
        Some(Self {
            plugin: plugin.into(),
            kinds,
        })
    }

    /// The kinds of file that the plugin provides and the run does not apply: at least one,
    /// each once, in the order of [`PluginContentKind::ALL`]. The list is read-only, so the
    /// data always keeps the shape that the schema and the reader take.
    #[must_use]
    pub fn kinds(&self) -> &[PluginContentKind] {
        &self.kinds
    }
}

/// Where a payload item sits, as a review notice names it under `items`.
// It is read from an object with `role` and `line`, and a positional array is refused, as
// the schema refuses it. The note is a comment so it stays out of the published schema.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[non_exhaustive]
pub struct ItemLocation {
    /// The payload item's role.
    pub role: ItemRole,
    /// The payload item's one-based line: in the revision, except for `dropped` and
    /// `original_document`, which sit in the original.
    pub line: NonZeroUsize,
}

/// The fields of an [`ItemLocation`]. `flatten` makes serde read a map and never a sequence.
#[derive(Deserialize)]
struct ItemLocationFields {
    role: ItemRole,
    #[serde(deserialize_with = "whole")]
    line: NonZeroUsize,
}

/// Wraps [`ItemLocationFields`] so that serde reads it with `deserialize_map` only.
#[derive(Deserialize)]
struct ItemLocationMap {
    #[serde(flatten)]
    fields: ItemLocationFields,
}

impl<'de> Deserialize<'de> for ItemLocation {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let ItemLocationMap { fields } = ItemLocationMap::deserialize(deserializer)?;
        Ok(Self {
            role: fields.role,
            line: fields.line,
        })
    }
}

impl ItemLocation {
    /// A location with its role and line.
    #[must_use]
    pub const fn new(role: ItemRole, line: NonZeroUsize) -> Self {
        Self { role, line }
    }
}

/// Where the author model of a review came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AuthorSource {
    /// The `--author-model` flag.
    Flag,
    /// The config.
    Config,
    /// No author model is set.
    #[serde(rename = "none")]
    Unset,
}

/// Where the reviewer model that matches the author came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReviewerSource {
    /// The `--reviewer-model` flag.
    Flag,
    /// The config.
    Config,
    /// The model the provider declares.
    Provider,
    /// The model the provider reported for the items.
    Reported,
}

/// Where the model a review asked for came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RequestedSource {
    /// The `--reviewer-model` flag.
    Flag,
    /// The config.
    Config,
}

/// A reviewer that is the author's model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(transform = model_same_conditions)]
#[non_exhaustive]
pub struct ModelSameNoticeData {
    /// The author model name.
    pub author: String,
    /// Where the author model came from.
    pub author_source: AuthorSource,
    /// The reviewer model name that matches the author.
    pub reviewer: String,
    /// Where the reviewer model came from.
    pub reviewer_source: ReviewerSource,
    /// The payload items the reported model covers. Present when `reviewer_source` is
    /// `reported`, and absent otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(transform = absent_not_null, length(min = 1))]
    pub items: Option<Vec<ItemLocation>>,
}

/// The wire shape of [`ModelSameNoticeData`], before its `items` rule is checked.
#[derive(Deserialize)]
struct ModelSameWire {
    author: String,
    author_source: AuthorSource,
    reviewer: String,
    reviewer_source: ReviewerSource,
    #[serde(default, deserialize_with = "present")]
    items: Option<Vec<ItemLocation>>,
}

impl<'de> Deserialize<'de> for ModelSameNoticeData {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let wire = ModelSameWire::deserialize(deserializer)?;
        let data = Self {
            author: wire.author,
            author_source: wire.author_source,
            reviewer: wire.reviewer,
            reviewer_source: wire.reviewer_source,
            items: wire.items,
        };
        if data.items_agree() {
            Ok(data)
        } else {
            Err(serde::de::Error::custom(NoticeError::DataShape(
                REVIEW_MODEL_SAME.to_owned(),
            )))
        }
    }
}

/// A reported model that is not the model the review asked for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[non_exhaustive]
pub struct ModelMismatchNoticeData {
    /// The reviewer model the review asked for.
    pub requested: String,
    /// Where the requested model came from.
    pub requested_source: RequestedSource,
    /// The model the provider reports.
    pub reported: String,
    /// The payload items the reported model covers.
    #[schemars(length(min = 1))]
    pub items: Vec<ItemLocation>,
}

/// The wire shape of [`ModelMismatchNoticeData`], before its `items` rule is checked.
#[derive(Deserialize)]
struct ModelMismatchWire {
    requested: String,
    requested_source: RequestedSource,
    reported: String,
    items: Vec<ItemLocation>,
}

impl<'de> Deserialize<'de> for ModelMismatchNoticeData {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let wire = ModelMismatchWire::deserialize(deserializer)?;
        Self::new(
            wire.requested,
            wire.requested_source,
            wire.reported,
            wire.items,
        )
        .map_err(serde::de::Error::custom)
    }
}

impl PathBudgetNoticeData {
    /// The data of a budget that stopped work at `path`.
    #[must_use]
    pub fn new(budget: impl Into<String>, limit: u64, path: impl Into<String>) -> Self {
        Self {
            budget: budget.into(),
            limit,
            path: path.into(),
        }
    }
}

impl DiagramUncheckedNoticeData {
    /// The data of a diagram of format `kind` that no diagram rule read, with the line of its
    /// opening fence, or no line for a diagram file.
    #[must_use]
    pub fn new(kind: impl Into<String>, line: Option<NonZeroUsize>) -> Self {
        Self {
            kind: kind.into(),
            line,
        }
    }
}

impl UnknownRuleNoticeData {
    /// The data of a rule id that no rule has, with the position of the key when known.
    #[must_use]
    pub fn new(
        rule: impl Into<String>,
        line: Option<NonZeroUsize>,
        column: Option<NonZeroUsize>,
    ) -> Self {
        Self {
            rule: rule.into(),
            line,
            column,
        }
    }
}

impl RenamedRuleNoticeData {
    /// The data of a renamed rule id, with the position of the key when known.
    #[must_use]
    pub fn new(
        rule: impl Into<String>,
        renamed_to: impl Into<String>,
        line: Option<NonZeroUsize>,
        column: Option<NonZeroUsize>,
    ) -> Self {
        Self {
            rule: rule.into(),
            renamed_to: renamed_to.into(),
            line,
            column,
        }
    }
}

impl ModelMismatchNoticeData {
    /// The data of a reported model that is not the requested one. `items` lists the payload
    /// items the reported model covers, at least one.
    ///
    /// # Errors
    /// [`NoticeError::DataShape`] when `items` is empty.
    pub fn new(
        requested: impl Into<String>,
        requested_source: RequestedSource,
        reported: impl Into<String>,
        items: Vec<ItemLocation>,
    ) -> Result<Self, NoticeError> {
        if items.is_empty() {
            return Err(NoticeError::DataShape(
                REVIEW_MODEL_REPORTED_MISMATCH.to_owned(),
            ));
        }
        Ok(Self {
            requested: requested.into(),
            requested_source,
            reported: reported.into(),
            items,
        })
    }
}

/// `items` is required when the reviewer is the reported model, and absent otherwise.
fn model_same_conditions(schema: &mut Schema) {
    let conditions = schemars::json_schema!({"allOf": [
        {
            "if": {
                "properties": {"reviewer_source": {"const": "reported"}},
                "required": ["reviewer_source"],
            },
            "then": {"required": ["items"]},
        },
        {
            "if": {
                "properties": {"reviewer_source": {"enum": ["flag", "config", "provider"]}},
                "required": ["reviewer_source"],
            },
            "then": {"not": {"required": ["items"]}},
        },
    ]});
    if let Some(all_of) = conditions.get("allOf") {
        schema.insert("allOf".into(), all_of.clone());
    }
}

impl ModelSameNoticeData {
    /// The data of a reviewer that is the author's model. `items` lists the payload items the
    /// reported model covers: at least one when `reviewer_source` is
    /// [`ReviewerSource::Reported`], and empty otherwise.
    ///
    /// # Errors
    /// [`NoticeError::DataShape`] when `items` and `reviewer_source` do not agree.
    pub fn new(
        author: impl Into<String>,
        author_source: AuthorSource,
        reviewer: impl Into<String>,
        reviewer_source: ReviewerSource,
        items: Vec<ItemLocation>,
    ) -> Result<Self, NoticeError> {
        let data = Self {
            author: author.into(),
            author_source,
            reviewer: reviewer.into(),
            reviewer_source,
            items: (!items.is_empty()).then_some(items),
        };
        if data.items_agree() {
            Ok(data)
        } else {
            Err(NoticeError::DataShape(REVIEW_MODEL_SAME.to_owned()))
        }
    }

    /// Whether `items` agrees with `reviewer_source`: at least one item for a reported
    /// reviewer, none for any other.
    fn items_agree(&self) -> bool {
        match (&self.reviewer_source, &self.items) {
            (ReviewerSource::Reported, Some(items)) => !items.is_empty(),
            (ReviewerSource::Reported, None) => false,
            (_, items) => items.is_none(),
        }
    }
}

impl PluginEnvNestedIgnoredNoticeData {
    /// The data for the nested config file `config`, as the report shows it, and the ids of
    /// the plugins whose entries there list variables.
    #[must_use]
    pub fn new<I, S>(config: impl Into<String>, plugins: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            config: config.into(),
            plugins: plugins.into_iter().map(Into::into).collect(),
        }
    }
}

/// The data of a typed notice code, with that code. Each constructor serves one code, so a
/// code and a shape that do not match cannot be built. [`crate::Notice::from_catalog_data`]
/// takes the notice code from here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoticeData {
    code: &'static str,
    shape: Shape,
}

/// The shape behind a [`NoticeData`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
enum Shape {
    Rules(RulesNoticeData),
    Unsupported(UnsupportedNoticeData),
    DiagramUnchecked(DiagramUncheckedNoticeData),
    Budget(BudgetNoticeData),
    PathBudget(PathBudgetNoticeData),
    UnknownRule(UnknownRuleNoticeData),
    RenamedRule(RenamedRuleNoticeData),
    ModelSame(ModelSameNoticeData),
    ModelMismatch(ModelMismatchNoticeData),
    ContentNotApplied(PluginContentNotAppliedNoticeData),
    SettingIgnored(PluginSettingIgnoredNoticeData),
    EnvNestedIgnored(PluginEnvNestedIgnoredNoticeData),
    Terms(TermsNoticeData),
    InputUnsupported(InputUnsupportedNoticeData),
}

impl NoticeData {
    fn rules<I, S>(code: &'static str, rules: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            code,
            shape: Shape::Rules(RulesNoticeData {
                rules: rules.into_iter().map(Into::into).collect(),
            }),
        }
    }

    /// Data for `rule-kind-not-implemented`: the rules of a kind the engine does not run.
    #[must_use]
    pub fn rule_kind_not_implemented<I, S>(rules: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self::rules(RULE_KIND_NOT_IMPLEMENTED, rules)
    }

    /// Data for `rule-style-not-implemented`: the capitalization rules of a style the engine
    /// does not run.
    #[must_use]
    pub fn rule_style_not_implemented<I, S>(rules: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self::rules(RULE_STYLE_NOT_IMPLEMENTED, rules)
    }

    /// Data for `comment-rules-not-run`: the default rules that cannot run on comments.
    #[must_use]
    pub fn comment_rules_not_run<I, S>(rules: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self::rules(COMMENT_RULES_NOT_RUN, rules)
    }

    /// Data for `comment-rule-named-not-run`: the rules named by the user that cannot run on
    /// comments.
    #[must_use]
    pub fn comment_rule_named_not_run<I, S>(rules: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self::rules(COMMENT_RULE_NAMED_NOT_RUN, rules)
    }

    /// Data for `cases-rule-unchecked`: the rules the case runner could not check.
    #[must_use]
    pub fn cases_rule_unchecked<I, S>(rules: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self::rules(CASES_RULE_UNCHECKED, rules)
    }

    /// Data for `extract-unsupported`: content that no extractor reads.
    #[must_use]
    pub fn extract_unsupported(document: impl Into<String>, kind: impl Into<String>) -> Self {
        Self {
            code: EXTRACT_UNSUPPORTED,
            shape: Shape::Unsupported(UnsupportedNoticeData {
                document: document.into(),
                kind: kind.into(),
            }),
        }
    }

    /// Data for `diagram-unchecked`: a diagram of format `kind` that no diagram rule read.
    /// `line` is the line of its opening fence, and `None` for a diagram file.
    #[must_use]
    pub fn diagram_unchecked(kind: impl Into<String>, line: Option<NonZeroUsize>) -> Self {
        Self {
            code: DIAGRAM_UNCHECKED,
            shape: Shape::DiagramUnchecked(DiagramUncheckedNoticeData::new(kind, line)),
        }
    }

    /// Data for `extract-budget`: an extraction that stopped at a cap.
    #[must_use]
    pub fn extract_budget(budget: impl Into<String>, limit: u64) -> Self {
        Self {
            code: EXTRACT_BUDGET,
            shape: Shape::Budget(BudgetNoticeData {
                budget: budget.into(),
                limit,
            }),
        }
    }

    /// Data for `rules-budget-exceeded`: a plugin load that passed a rules budget (policies.md,
    /// section 1.9). `budget` is one of the `PluginBudget` names, such as `plugin-files` or
    /// `plugin-run-rules`, and `path` is the plugin directory as the report shows it: relative
    /// to the root, or `<external>/<directory name>` outside it.
    ///
    /// The schema holds the code's `data` to [`BudgetNoticeData`], so `budget` and `limit` are
    /// required. `path` is a key that shape allows beside them, written when the refusal names
    /// a plugin directory. Every synced plugin's refusal names one; a plugin no directory holds,
    /// such as the embedded core, has none.
    #[must_use]
    pub fn rules_budget_exceeded(
        budget: impl Into<String>,
        limit: u64,
        path: Option<String>,
    ) -> Self {
        match path {
            Some(path) => Self::path_budget(RULES_BUDGET_EXCEEDED, budget, limit, path),
            None => Self {
                code: RULES_BUDGET_EXCEEDED,
                shape: Shape::Budget(BudgetNoticeData {
                    budget: budget.into(),
                    limit,
                }),
            },
        }
    }

    /// Data for `context-budget-exceeded`: a document that passed a context budget. `path` is
    /// the document as the report shows it.
    #[must_use]
    pub fn context_budget_exceeded(
        budget: impl Into<String>,
        limit: u64,
        path: impl Into<String>,
    ) -> Self {
        Self::path_budget(CONTEXT_BUDGET_EXCEEDED, budget, limit, path)
    }

    /// Data for `config-budget-exceeded`: a config load that passed a budget. `path` is the
    /// config file as the report shows it.
    #[must_use]
    pub fn config_budget_exceeded(
        budget: impl Into<String>,
        limit: u64,
        path: impl Into<String>,
    ) -> Self {
        Self::path_budget(CONFIG_BUDGET_EXCEEDED, budget, limit, path)
    }

    fn path_budget(
        code: &'static str,
        budget: impl Into<String>,
        limit: u64,
        path: impl Into<String>,
    ) -> Self {
        Self {
            code,
            shape: Shape::PathBudget(PathBudgetNoticeData::new(budget, limit, path)),
        }
    }

    /// Data for `config-unknown-rule`: a rule id that a config layer names and no rule has.
    #[must_use]
    pub fn config_unknown_rule(
        rule: impl Into<String>,
        line: Option<NonZeroUsize>,
        column: Option<NonZeroUsize>,
    ) -> Self {
        Self {
            code: CONFIG_UNKNOWN_RULE,
            shape: Shape::UnknownRule(UnknownRuleNoticeData::new(rule, line, column)),
        }
    }

    /// Data for `config-renamed-rule`: a rule id that 3.0 renamed. `rule` is the old id as
    /// written and `renamed_to` the id it was read as.
    #[must_use]
    pub fn config_renamed_rule(
        rule: impl Into<String>,
        renamed_to: impl Into<String>,
        line: Option<NonZeroUsize>,
        column: Option<NonZeroUsize>,
    ) -> Self {
        Self {
            code: CONFIG_RENAMED_RULE,
            shape: Shape::RenamedRule(RenamedRuleNoticeData::new(rule, renamed_to, line, column)),
        }
    }

    /// Data for `review-model-same`: a reviewer that is the author's model. `items` lists
    /// the payload items the reported model covers, and is empty unless `reviewer_source` is
    /// [`ReviewerSource::Reported`], when it needs at least one.
    ///
    /// # Errors
    /// [`NoticeError::DataShape`] when `items` and `reviewer_source` do not agree.
    pub fn review_model_same(
        author: impl Into<String>,
        author_source: AuthorSource,
        reviewer: impl Into<String>,
        reviewer_source: ReviewerSource,
        items: Vec<ItemLocation>,
    ) -> Result<Self, NoticeError> {
        let data =
            ModelSameNoticeData::new(author, author_source, reviewer, reviewer_source, items)?;
        Ok(Self {
            code: REVIEW_MODEL_SAME,
            shape: Shape::ModelSame(data),
        })
    }

    /// Data for `review-model-reported-mismatch`: a reported model that is not the requested
    /// one. `items` lists the payload items the reported model covers, at least one.
    ///
    /// # Errors
    /// [`NoticeError::DataShape`] when `items` is empty.
    pub fn review_model_reported_mismatch(
        requested: impl Into<String>,
        requested_source: RequestedSource,
        reported: impl Into<String>,
        items: Vec<ItemLocation>,
    ) -> Result<Self, NoticeError> {
        let data = ModelMismatchNoticeData::new(requested, requested_source, reported, items)?;
        Ok(Self {
            code: REVIEW_MODEL_REPORTED_MISMATCH,
            shape: Shape::ModelMismatch(data),
        })
    }

    /// Data for `plugin-content-not-applied`: a synced plugin whose files of some kinds the
    /// run does not apply.
    #[must_use]
    pub fn plugin_content_not_applied(data: PluginContentNotAppliedNoticeData) -> Self {
        Self {
            code: PLUGIN_CONTENT_NOT_APPLIED,
            shape: Shape::ContentNotApplied(data),
        }
    }

    /// Data for `plugin-setting-ignored`: a key that plugin `plugin`'s genre or style sets but may
    /// not set, and that the run drops. It is a `categories` or `rules` key of another plugin,
    /// core included, or a style's `terms` key such as `terms.allow`.
    #[must_use]
    pub fn plugin_setting_ignored(plugin: impl Into<String>, key: impl Into<String>) -> Self {
        Self {
            code: PLUGIN_SETTING_IGNORED,
            shape: Shape::SettingIgnored(PluginSettingIgnoredNoticeData {
                plugin: plugin.into(),
                key: key.into(),
            }),
        }
    }

    /// Data for `plugin-env-nested-ignored`: the nested config file `config`, as the report
    /// shows it, whose `[[plugins]]` entries for `plugins` list variables that the run did not
    /// grant, because only the run's root config grants (config.md, section 1.3.1).
    #[must_use]
    pub fn plugin_env_nested_ignored<I, S>(config: impl Into<String>, plugins: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            code: PLUGIN_ENV_NESTED_IGNORED,
            shape: Shape::EnvNestedIgnored(PluginEnvNestedIgnoredNoticeData::new(config, plugins)),
        }
    }

    /// Data for `term-exemption-refused`: the spellings of project, plugin or style terms that
    /// exempt no span from lexical rules, because each is a lowercase single word.
    #[must_use]
    pub fn term_exemption_refused<I, S>(terms: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            code: TERM_EXEMPTION_REFUSED,
            shape: Shape::Terms(TermsNoticeData {
                terms: terms.into_iter().map(Into::into).collect(),
            }),
        }
    }

    /// Data for `input-unsupported` on a document's `unchecked`: a whole input of `format`
    /// that no extractor reads (plugin-protocol.md section 5.5.1).
    #[must_use]
    pub const fn input_unsupported(format: InputFormat) -> Self {
        Self {
            code: INPUT_UNSUPPORTED,
            shape: Shape::InputUnsupported(InputUnsupportedNoticeData { format }),
        }
    }

    /// The notice code this data belongs to.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        self.code
    }

    /// Whether `code` is the code of this data.
    #[must_use]
    pub fn serves(&self, code: &str) -> bool {
        self.code == code
    }

    /// Whether `data` has the shape that `code` declares. A code with no typed shape accepts
    /// any object. Unknown keys are allowed, as in the schema. The check reads the same
    /// shape types that generate the schema.
    pub(crate) fn fits(code: &str, data: &Value) -> bool {
        if RULES_CODES.contains(&code) {
            RulesNoticeData::deserialize(data).is_ok()
        } else if UNSUPPORTED_CODES.contains(&code) {
            UnsupportedNoticeData::deserialize(data).is_ok()
        } else if BUDGET_CODES.contains(&code) {
            BudgetNoticeData::deserialize(data).is_ok()
        } else if PATH_BUDGET_CODES.contains(&code) {
            PathBudgetNoticeData::deserialize(data).is_ok()
        } else if UNKNOWN_RULE_CODES.contains(&code) {
            UnknownRuleNoticeData::deserialize(data).is_ok()
        } else if RENAMED_RULE_CODES.contains(&code) {
            RenamedRuleNoticeData::deserialize(data).is_ok()
        } else if DIAGRAM_UNCHECKED_CODES.contains(&code) {
            DiagramUncheckedNoticeData::deserialize(data).is_ok()
        } else if MODEL_SAME_CODES.contains(&code) {
            ModelSameNoticeData::deserialize(data).is_ok()
        } else if MODEL_MISMATCH_CODES.contains(&code) {
            ModelMismatchNoticeData::deserialize(data).is_ok()
        } else if CONTENT_NOT_APPLIED_CODES.contains(&code) {
            PluginContentNotAppliedNoticeData::deserialize(data).is_ok()
        } else if SETTING_IGNORED_CODES.contains(&code) {
            PluginSettingIgnoredNoticeData::deserialize(data).is_ok()
        } else if ENV_NESTED_IGNORED_CODES.contains(&code) {
            PluginEnvNestedIgnoredNoticeData::deserialize(data).is_ok()
        } else if TERMS_CODES.contains(&code) {
            TermsNoticeData::deserialize(data).is_ok()
        } else if INPUT_UNSUPPORTED_CODES.contains(&code) {
            InputUnsupportedNoticeData::deserialize(data).is_ok()
        } else {
            true
        }
    }

    /// The object a notice writes for this data.
    pub(crate) fn into_map(self) -> Map<String, Value> {
        // The shapes hold only strings and integers, so they always serialize to an object.
        // A failure would drop the data, never panic, and the assertion catches it in tests.
        let value = serde_json::to_value(&self.shape);
        debug_assert!(
            matches!(value, Ok(Value::Object(_))),
            "notice data serializes to an object"
        );
        match value {
            Ok(Value::Object(map)) => map,
            _ => Map::new(),
        }
    }
}

/// The schema of `Notice.data`: an object, with every typed shape registered in `$defs` so
/// the per-code conditions of [`data_conditions`] can name them.
pub(crate) fn data_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    generator.subschema_for::<RulesNoticeData>();
    generator.subschema_for::<UnsupportedNoticeData>();
    generator.subschema_for::<BudgetNoticeData>();
    generator.subschema_for::<PathBudgetNoticeData>();
    generator.subschema_for::<UnknownRuleNoticeData>();
    generator.subschema_for::<RenamedRuleNoticeData>();
    generator.subschema_for::<ModelSameNoticeData>();
    generator.subschema_for::<ModelMismatchNoticeData>();
    generator.subschema_for::<ItemLocation>();
    generator.subschema_for::<DiagramUncheckedNoticeData>();
    generator.subschema_for::<PluginContentNotAppliedNoticeData>();
    generator.subschema_for::<PluginSettingIgnoredNoticeData>();
    generator.subschema_for::<TermsNoticeData>();
    generator.subschema_for::<InputUnsupportedNoticeData>();
    generator.subschema_for::<PluginEnvNestedIgnoredNoticeData>();
    schemars::json_schema!({ "type": "object" })
}

/// The `allOf` entries of the notice schema: for each typed code, `if code then data` is the
/// shape. A code with no typed shape keeps the generic object. New groups go last, so the
/// entries before them keep their index.
pub(crate) fn data_conditions() -> Value {
    let groups: [(&[&str], &str); 14] = [
        (RULES_CODES, "RulesNoticeData"),
        (UNSUPPORTED_CODES, "UnsupportedNoticeData"),
        (BUDGET_CODES, "BudgetNoticeData"),
        (PATH_BUDGET_CODES, "PathBudgetNoticeData"),
        (UNKNOWN_RULE_CODES, "UnknownRuleNoticeData"),
        (MODEL_SAME_CODES, "ModelSameNoticeData"),
        (MODEL_MISMATCH_CODES, "ModelMismatchNoticeData"),
        (DIAGRAM_UNCHECKED_CODES, "DiagramUncheckedNoticeData"),
        (
            CONTENT_NOT_APPLIED_CODES,
            "PluginContentNotAppliedNoticeData",
        ),
        (SETTING_IGNORED_CODES, "PluginSettingIgnoredNoticeData"),
        (INPUT_UNSUPPORTED_CODES, "InputUnsupportedNoticeData"),
        (TERMS_CODES, "TermsNoticeData"),
        (RENAMED_RULE_CODES, "RenamedRuleNoticeData"),
        (ENV_NESTED_IGNORED_CODES, "PluginEnvNestedIgnoredNoticeData"),
    ];
    Value::Array(
        groups
            .iter()
            .flat_map(|(codes, shape)| {
                codes.iter().map(move |code| {
                    if_then(
                        &Value::from(json_schema!({"properties": {"code": {"const": code}}, "required": ["code"]})),
                        &Value::from(json_schema!({"properties": {"data": {"$ref": format!("#/$defs/{shape}")}}})),
                    )
                })
            })
            .collect(),
    )
}
