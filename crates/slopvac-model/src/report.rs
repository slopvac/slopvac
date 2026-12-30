use std::num::NonZeroUsize;

use schemars::{JsonSchema, Schema, json_schema};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::edit::{Edit, EditError, sorted_without_overlap};
use crate::ids::{CategoryName, Contexts, PluginId, RuleId, SchemaVersion, Severity};
use crate::notice_data::{NoticeData, data_conditions, data_schema};
use crate::origin::Origin;
use crate::schema::{absent_not_null, dependent_required, if_then, x_extensions};
use crate::span::{LineCol, LineColError, Span};
use crate::values::{
    Density, GenreRef, KebabName, NonEmptyString, Score, present, required_nullable,
};
use crate::whole::{present_whole, whole};

/// `budget` is always written, as a non-negative number or `null`.
fn nullable_budget(_: &mut schemars::SchemaGenerator) -> Schema {
    schemars::json_schema!({ "type": ["number", "null"], "minimum": 0 })
}

/// The schema of a count: a non-negative integer, shared as `$defs/Count`.
pub(crate) struct Count;

impl JsonSchema for Count {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Count".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> Schema {
        schemars::json_schema!({ "type": "integer", "minimum": 0 })
    }
}

/// How strongly a finding indicates machine-written text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum AiSignal {
    /// Strong signal.
    Strong,
    /// Weak signal.
    Weak,
    /// No signal.
    None,
}

/// Severity of a [`Notice`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
#[schemars(inline)]
pub enum NoticeLevel {
    /// Informational.
    Info,
    /// Needs attention.
    Warning,
}

/// A stable, machine-readable fact with a human message. Consumers branch on `code`, never on
/// `message`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(transform = x_extensions, extend("allOf" = data_conditions()))]
#[non_exhaustive]
pub struct Notice {
    /// Stable kebab-case identifier. A code is never reused for a different meaning.
    pub code: KebabName,
    /// Level.
    pub level: NoticeLevel,
    /// Human message.
    pub message: NonEmptyString,
    /// File the notice concerns, when it concerns one.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(transform = absent_not_null)]
    pub path: Option<String>,
    /// Details as a JSON object; a value may be any JSON value, including a nested object or
    /// array. Each notice code documents its own keys. Consumers must ignore keys they do
    /// not know. Omitted when the notice has none.
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    #[schemars(schema_with = "data_schema")]
    pub data: serde_json::Map<String, Value>,
}

/// [`Notice`] is `#[non_exhaustive]`, so a new field does not break callers. Its fields stay
/// `pub` for reading. Outside this crate, build a notice with [`Notice::from_catalog`] or
/// [`Notice::from_catalog_data`], and set `path` and `data` with [`Notice::with_path`],
/// [`Notice::with`] and [`Notice::with_data`]. This note is not on the type, because the
/// type doc is the description in the published schema.
impl Notice {
    /// Build a notice from an already-validated catalog message without further checks.
    /// For a raw code and text, pass [`crate::NoticeMessage::new`].
    #[must_use]
    pub fn from_catalog(level: NoticeLevel, catalog: crate::NoticeMessage) -> Self {
        let (code, message) = catalog.into_parts();
        Self {
            code,
            level,
            message,
            path: None,
            data: serde_json::Map::new(),
        }
    }

    /// Build a notice for a typed code. The notice takes its code from `data`, and its text
    /// from `message`, so a code and a shape that do not match cannot be built. The caller
    /// passes the message that renders the same code; a test of each caller keeps them equal.
    #[must_use]
    pub fn from_catalog_data(
        level: NoticeLevel,
        message: crate::NoticeMessage,
        data: NoticeData,
    ) -> Self {
        let (_, message) = message.into_parts();
        #[expect(
            clippy::expect_used,
            reason = "the codes of NoticeData are string constants, and a test checks that each is kebab-case"
        )]
        let code = KebabName::new(data.code()).expect("a notice data code is kebab-case");
        Self {
            code,
            level,
            message,
            path: None,
            data: data.into_map(),
        }
    }

    /// Validate and render an arbitrary catalog before constructing its notice.
    ///
    /// # Errors
    ///
    /// Returns the validation error from [`crate::NoticeMessage::try_from_catalog`].
    pub fn try_from_catalog(
        level: NoticeLevel,
        catalog: &dyn slopvac_messages::Catalog,
    ) -> crate::NoticeResult<Self> {
        crate::NoticeMessage::try_from_catalog(catalog)
            .map(|message| Self::from_catalog(level, message))
    }

    /// Returns the notice with typed `data` attached. This is the setter for a code with a
    /// typed shape; the published schema checks the shape per code.
    ///
    /// # Errors
    ///
    /// Returns [`crate::NoticeError::DataShape`] when the notice code does not carry the shape
    /// of `data`. The notice is dropped with the error, so a caller that wants to keep it
    /// clones it first.
    pub fn with(mut self, data: NoticeData) -> crate::NoticeResult<Self> {
        if !data.serves(self.code.as_str()) {
            return Err(crate::NoticeError::DataShape(self.code.as_str().to_owned()));
        }
        self.data = data.into_map();
        Ok(self)
    }

    /// Returns the notice with untyped `data` attached.
    ///
    /// The map is not checked against a shape. Use [`Notice::with`] for a code that has a
    /// typed shape. The CLI and the agents still use this method, until their codes get
    /// shapes.
    #[must_use]
    pub fn with_data(mut self, data: serde_json::Map<String, Value>) -> Self {
        self.data = data;
        self
    }

    /// Returns the notice with `path` set to the file it concerns.
    #[must_use]
    pub fn with_path(mut self, path: impl Into<String>) -> Self {
        self.path = Some(path.into());
        self
    }
}

/// The wire form of a [`Notice`], before the shape of its `data` is checked.
#[derive(Deserialize)]
struct NoticeWire {
    code: KebabName,
    level: NoticeLevel,
    message: NonEmptyString,
    #[serde(default, deserialize_with = "present")]
    path: Option<String>,
    #[serde(default, deserialize_with = "present")]
    data: Option<serde_json::Map<String, Value>>,
}

impl<'de> Deserialize<'de> for Notice {
    /// Reads a notice and, for a code with a typed shape, checks `data` against that shape.
    /// Absent `data` is allowed, and so are keys the shape does not name. The error names the
    /// code and never the data.
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let wire = NoticeWire::deserialize(deserializer)?;
        let data = match wire.data {
            None => serde_json::Map::new(),
            Some(map) => {
                let value = Value::Object(map);
                if !NoticeData::fits(wire.code.as_str(), &value) {
                    return Err(serde::de::Error::custom(crate::NoticeError::DataShape(
                        wire.code.as_str().to_owned(),
                    )));
                }
                match value {
                    Value::Object(map) => map,
                    _ => serde_json::Map::new(),
                }
            }
        };
        Ok(Self {
            code: wire.code,
            level: wire.level,
            message: wire.message,
            path: wire.path,
            data,
        })
    }
}

/// The plugin that supplied a rule at run time: plugin id, plugin version and the
/// plugin-relative path of the defining file. A rule's citation of its own sources is the rule
/// field citation, not this.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = x_extensions)]
pub struct RuleProvenance {
    /// Owning plugin.
    #[serde(rename = "plugin")]
    pub plugin: PluginId,
    /// Plugin version.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(transform = absent_not_null)]
    pub version: Option<String>,
    /// Plugin source.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(transform = absent_not_null)]
    pub source: Option<String>,
}

/// A config layer, lowest priority first; `env` marks the sticky environment switches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[schemars(inline, extend("x-slopvac-extensible" = true))]
pub enum ConfigLayer {
    /// Built-in defaults.
    Core,
    /// Style plugin.
    Style,
    /// Genre settings.
    Genre,
    /// Extended config.
    Extends,
    /// Project config file.
    Project,
    /// Override block.
    Override,
    /// Document front matter.
    FrontMatter,
    /// Inline directive.
    Directive,
    /// Command line.
    Cli,
    /// Environment switches.
    Env,
}

/// Config layer and location a setting came from. Layer order and file semantics are in
/// docs/contract/config.md.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = x_extensions)]
pub struct ConfigSource {
    /// Layer name, lowest priority first: core, style, genre, extends, project, override,
    /// front-matter, directive, cli. env marks the sticky environment switches.
    pub layer: ConfigLayer,
    /// Path relative to the project root, or `plugin:<id>/<path>` for a plugin file. Absent where no
    /// file holds the value: core, cli and env.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(transform = absent_not_null)]
    pub file: Option<String>,
    /// One-based line.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_whole"
    )]
    #[schemars(transform = absent_not_null)]
    pub line: Option<NonZeroUsize>,
    /// One-based column.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_whole"
    )]
    #[schemars(transform = absent_not_null)]
    pub column: Option<NonZeroUsize>,
}

/// A machine-applicable correction. Edits address source bytes and never overlap.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "FixWire", into = "FixWire")]
#[schemars(with = "FixWire")]
pub struct Fix {
    edits: Vec<Edit>,
}

/// A machine-applicable correction. Edits address source bytes and never overlap.
#[derive(Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "Fix", transform = x_extensions)]
struct FixWire {
    /// Non-overlapping edits in original offsets.
    #[schemars(length(min = 1))]
    edits: Vec<Edit>,
}

/// Why a [`Fix`] cannot exist.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum FixError {
    /// A fix needs at least one edit.
    #[error("{}", crate::messages::ModelText::FixEmpty)]
    Empty,
    /// Two edits overlap.
    #[error(transparent)]
    Overlap(#[from] EditError),
}

impl Fix {
    /// Build a fix, rejecting an empty or overlapping edit set.
    pub fn new(edits: Vec<Edit>) -> Result<Self, FixError> {
        if edits.is_empty() {
            return Err(FixError::Empty);
        }
        sorted_without_overlap(&edits)?;
        Ok(Self { edits })
    }

    /// The edits in array order.
    #[must_use]
    pub fn edits(&self) -> &[Edit] {
        &self.edits
    }
}

impl TryFrom<FixWire> for Fix {
    type Error = FixError;
    fn try_from(wire: FixWire) -> Result<Self, FixError> {
        Self::new(wire.edits)
    }
}

impl From<Fix> for FixWire {
    fn from(fix: Fix) -> Self {
        Self { edits: fix.edits }
    }
}

/// Where a finding ends: the byte range and the display end position, always together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Extent {
    /// Byte range of the match.
    pub span: Span,
    /// Display position of the end.
    pub end: LineCol,
}

/// Why a finding cannot exist.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum FindingError {
    /// A line or column is zero.
    #[error(transparent)]
    Position(#[from] LineColError),
    /// `span`, `end_line` and `end_column` must all be present or all absent.
    #[error("{}", crate::messages::ModelText::FindingRange)]
    PartialExtent,
    /// A binary-host finding (one with an `origin`) cannot carry a `fix`.
    #[error("{}", crate::messages::ModelText::FindingOriginFix)]
    OriginWithFix,
}

/// One violation at one position. `line`, `column`, `end_line` and `end_column` are the display
/// position; `span` is the byte range. A finding with no source range, such as a metric over a
/// whole document, omits `span`, `end_line` and `end_column`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(try_from = "FindingWire")]
#[schemars(with = "FindingWire")]
pub struct Finding {
    /// Qualified rule id.
    rule_id: RuleId,
    /// Owning plugin.
    plugin: PluginId,
    /// Category: its bare id for the `core` plugin, `<plugin>:<category>` for another plugin.
    category: CategoryName,
    /// Severity.
    severity: Severity,
    /// Message.
    message: NonEmptyString,
    /// What the flagged text costs the reader, from the rule's `why`.
    why: Option<NonEmptyString>,
    /// The rule's documentation page, the address SARIF reports as `helpUri`.
    help_url: Option<NonEmptyString>,
    /// Display position of the start.
    start: LineCol,
    /// Byte range and end position; absent for whole-document findings.
    extent: Option<Extent>,
    /// Text contexts the match sits in.
    contexts: Contexts,
    /// AI signal.
    ai_signal: AiSignal,
    /// Matched source text.
    matched_text: String,
    /// Suggested fix.
    fix: Option<Fix>,
    /// Rule provenance.
    provenance: Option<RuleProvenance>,
    /// Segment of a container document that holds the match, if any.
    origin: Option<Origin>,
    /// A metric rule's measurement of a sentence, paragraph or document. Its extent shows
    /// where the measured unit sits; it marks no text that a fix may replace, so a plugin
    /// fixer never receives it. Not part of the wire format: a finding read back has `false`.
    measured: bool,
}

// Build a finding with `Finding::new` and the `with_*` methods, and read it through the
// accessors. The fields are private, so a finding with both an `origin` and a `fix` cannot be
// built: `new` sets neither, `with_fix` and `with_origin` reject the pair, and the wire decode
// checks it before it builds.
impl Finding {
    /// Build a finding from the fields every finding has. It starts with no extent (a
    /// whole-document finding), no contexts, empty matched text, and no fix, provenance or
    /// origin; the `with_*` methods add them.
    ///
    /// The fields are private: build a finding with [`Finding::new`] and the `with_*` methods, so a
    /// struct literal does not compile outside this crate.
    ///
    /// ```compile_fail,E0451
    /// use slopvac_model::{
    ///     AiSignal, CategoryName, Contexts, Finding, LineCol, NonEmptyString, PluginId, RuleId,
    ///     Severity,
    /// };
    ///
    /// let finding = Finding {
    ///     rule_id: RuleId::new("core:cat.rule").unwrap(),
    ///     plugin: PluginId::new("core").unwrap(),
    ///     category: CategoryName::new("cat").unwrap(),
    ///     severity: Severity::Warning,
    ///     message: NonEmptyString::new("m").unwrap(),
    ///     why: None,
    ///     help_url: None,
    ///     start: LineCol::new(1, 1).unwrap(),
    ///     extent: None,
    ///     contexts: Contexts::default(),
    ///     ai_signal: AiSignal::None,
    ///     matched_text: String::new(),
    ///     fix: None,
    ///     provenance: None,
    ///     origin: None,
    ///     measured: false,
    /// };
    /// ```
    #[must_use]
    pub fn new(
        rule_id: RuleId,
        plugin: PluginId,
        category: CategoryName,
        severity: Severity,
        message: NonEmptyString,
        start: LineCol,
        ai_signal: AiSignal,
    ) -> Self {
        Self {
            rule_id,
            plugin,
            category,
            severity,
            message,
            why: None,
            help_url: None,
            start,
            extent: None,
            contexts: Contexts::default(),
            ai_signal,
            matched_text: String::new(),
            fix: None,
            provenance: None,
            origin: None,
            measured: false,
        }
    }

    /// Mark the finding as a metric rule's measurement, whose extent locates the measured unit
    /// and authorizes no edit.
    #[must_use]
    pub fn measured(mut self) -> Self {
        self.measured = true;
        self
    }

    /// Whether the finding is a metric rule's measurement (see [`Finding::measured`]).
    #[must_use]
    pub fn is_measured(&self) -> bool {
        self.measured
    }

    /// Set the byte range and end position; `None` makes a whole-document finding.
    #[must_use]
    pub fn with_extent(mut self, extent: Option<Extent>) -> Self {
        self.extent = extent;
        self
    }

    /// Set the text contexts the match sits in.
    #[must_use]
    pub fn with_contexts(mut self, contexts: Contexts) -> Self {
        self.contexts = contexts;
        self
    }

    /// Set the matched source text.
    #[must_use]
    pub fn with_matched_text(mut self, matched_text: impl Into<String>) -> Self {
        self.matched_text = matched_text.into();
        self
    }

    /// Set the rule provenance.
    #[must_use]
    pub fn with_provenance(mut self, provenance: Option<RuleProvenance>) -> Self {
        self.provenance = provenance;
        self
    }

    /// Set the address of the rule's documentation page.
    #[must_use]
    pub fn with_help_url(mut self, help_url: Option<NonEmptyString>) -> Self {
        self.help_url = help_url;
        self
    }

    /// Set what the flagged text costs the reader, from the rule's `why`.
    #[must_use]
    pub fn with_why(mut self, why: Option<NonEmptyString>) -> Self {
        self.why = why;
        self
    }

    /// Set the suggested fix.
    ///
    /// # Errors
    ///
    /// [`FindingError::OriginWithFix`] when `fix` is `Some` and the finding has an origin.
    pub fn with_fix(mut self, fix: Option<Fix>) -> Result<Self, FindingError> {
        self.fix = fix;
        self.validate()?;
        Ok(self)
    }

    /// Set the segment of a container document that holds the match.
    ///
    /// # Errors
    ///
    /// [`FindingError::OriginWithFix`] when `origin` is `Some` and the finding has a fix.
    pub fn with_origin(mut self, origin: Option<Origin>) -> Result<Self, FindingError> {
        self.origin = origin;
        self.validate()?;
        Ok(self)
    }

    /// Drop the suggested fix. A finding without a fix meets every rule, so this cannot fail.
    pub fn clear_fix(&mut self) {
        self.fix = None;
    }

    /// Change the severity, as a genre or profile level does after the rule ran.
    pub fn set_severity(&mut self, severity: Severity) {
        self.severity = severity;
    }

    /// Qualified rule id.
    #[must_use]
    pub fn rule_id(&self) -> &RuleId {
        &self.rule_id
    }

    /// Owning plugin.
    #[must_use]
    pub fn plugin(&self) -> &PluginId {
        &self.plugin
    }

    /// Category: its bare id for the `core` plugin, `<plugin>:<category>` for another plugin.
    #[must_use]
    pub fn category(&self) -> &CategoryName {
        &self.category
    }

    /// Severity.
    #[must_use]
    pub fn severity(&self) -> Severity {
        self.severity
    }

    /// Message.
    #[must_use]
    pub fn message(&self) -> &NonEmptyString {
        &self.message
    }

    /// What the flagged text costs the reader, from the rule's `why`.
    #[must_use]
    pub fn why(&self) -> Option<&NonEmptyString> {
        self.why.as_ref()
    }

    /// The rule's documentation page, when the report names one.
    #[must_use]
    pub fn help_url(&self) -> Option<&NonEmptyString> {
        self.help_url.as_ref()
    }

    /// Display position of the start.
    #[must_use]
    pub fn start(&self) -> LineCol {
        self.start
    }

    /// Byte range and end position; `None` for a whole-document finding.
    #[must_use]
    pub fn extent(&self) -> Option<Extent> {
        self.extent
    }

    /// Text contexts the match sits in.
    #[must_use]
    pub fn contexts(&self) -> &Contexts {
        &self.contexts
    }

    /// AI signal.
    #[must_use]
    pub fn ai_signal(&self) -> AiSignal {
        self.ai_signal
    }

    /// Matched source text.
    #[must_use]
    pub fn matched_text(&self) -> &str {
        &self.matched_text
    }

    /// Suggested fix.
    #[must_use]
    pub fn fix(&self) -> Option<&Fix> {
        self.fix.as_ref()
    }

    /// Rule provenance.
    #[must_use]
    pub fn provenance(&self) -> Option<&RuleProvenance> {
        self.provenance.as_ref()
    }

    /// Segment of a container document that holds the match, if any.
    #[must_use]
    pub fn origin(&self) -> Option<&Origin> {
        self.origin.as_ref()
    }

    /// A finding with an `origin` carries no `fix`; `with_fix` and `with_origin` run it after
    /// each change.
    fn validate(&self) -> Result<(), FindingError> {
        check_origin_fix(self.origin.as_ref(), self.fix.as_ref())
    }
}

/// A finding with an `origin` carries no `fix`; the one rule behind `validate` and the wire decode.
fn check_origin_fix(origin: Option<&Origin>, fix: Option<&Fix>) -> Result<(), FindingError> {
    if origin.is_some() && fix.is_some() {
        Err(FindingError::OriginWithFix)
    } else {
        Ok(())
    }
}

impl Serialize for Finding {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        FindingWire::from(self.clone()).serialize(serializer)
    }
}

/// One violation at one position. `line`, `column`, `end_line` and `end_column` are the display
/// position; `span` is the byte range. A finding with no source range, such as a metric over a
/// whole document, omits `span`, `end_line` and `end_column`.
#[derive(Serialize, Deserialize, JsonSchema)]
#[schemars(
    rename = "Finding",
    transform = x_extensions,
    extend(
        "dependentRequired" = dependent_required(&[
            ("span", &["end_line", "end_column"]),
            ("end_line", &["end_column", "span"]),
            ("end_column", &["end_line", "span"]),
        ]),
        "not" = {"required": ["origin", "fix"]}
    )
)]
struct FindingWire {
    /// Qualified rule id.
    rule_id: RuleId,
    /// Owning plugin.
    #[serde(rename = "plugin")]
    plugin: PluginId,
    /// Category: its bare id for the `core` plugin, `<plugin>:<category>` for another plugin.
    category: CategoryName,
    /// Severity.
    severity: Severity,
    /// Message.
    message: NonEmptyString,
    /// What the flagged text costs the reader, from the rule's `why`. Absent when the rule
    /// states none.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(transform = absent_not_null)]
    why: Option<NonEmptyString>,
    /// The rule's documentation page, the address SARIF reports as `helpUri`. Present for a
    /// rule of the built-in plugin `core` when the build has a docs address, and absent for a
    /// rule of another plugin or a build without one.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(transform = absent_not_null)]
    help_url: Option<NonEmptyString>,
    /// Byte range; absent for whole-document findings.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(transform = absent_not_null)]
    span: Option<Span>,
    /// Start line.
    #[serde(deserialize_with = "whole")]
    #[schemars(range(min = 1))]
    line: usize,
    /// Start column.
    #[serde(deserialize_with = "whole")]
    #[schemars(range(min = 1))]
    column: usize,
    /// End line; present with `span`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_whole"
    )]
    #[schemars(range(min = 1), transform = absent_not_null)]
    end_line: Option<usize>,
    /// End column; present with `span`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_whole"
    )]
    #[schemars(range(min = 1), transform = absent_not_null)]
    end_column: Option<usize>,
    /// Text contexts the match sits in, such as prose or code-comment.
    contexts: Contexts,
    /// AI signal.
    ai_signal: AiSignal,
    /// Matched source text.
    matched_text: String,
    /// Suggested fix.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(transform = absent_not_null)]
    fix: Option<Fix>,
    /// Rule provenance.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(transform = absent_not_null)]
    provenance: Option<RuleProvenance>,
    /// Segment of a container document that holds the match.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(transform = absent_not_null)]
    origin: Option<Origin>,
}

impl TryFrom<FindingWire> for Finding {
    type Error = FindingError;
    fn try_from(w: FindingWire) -> Result<Self, FindingError> {
        check_origin_fix(w.origin.as_ref(), w.fix.as_ref())?;
        let extent = match (w.span, w.end_line, w.end_column) {
            (None, None, None) => None,
            (Some(span), Some(line), Some(column)) => Some(Extent {
                span,
                end: LineCol::new(line, column)?,
            }),
            _ => return Err(FindingError::PartialExtent),
        };
        Self::new(
            w.rule_id,
            w.plugin,
            w.category,
            w.severity,
            w.message,
            LineCol::new(w.line, w.column)?,
            w.ai_signal,
        )
        .with_extent(extent)
        .with_contexts(w.contexts)
        .with_matched_text(w.matched_text)
        .with_provenance(w.provenance)
        .with_why(w.why)
        .with_help_url(w.help_url)
        .with_fix(w.fix)?
        .with_origin(w.origin)
    }
}

impl From<Finding> for FindingWire {
    fn from(f: Finding) -> Self {
        Self {
            rule_id: f.rule_id,
            plugin: f.plugin,
            category: f.category,
            severity: f.severity,
            message: f.message,
            why: f.why,
            help_url: f.help_url,
            span: f.extent.map(|e| e.span),
            line: f.start.line(),
            column: f.start.column(),
            end_line: f.extent.map(|e| e.end.line()),
            end_column: f.extent.map(|e| e.end.column()),
            contexts: f.contexts,
            ai_signal: f.ai_signal,
            matched_text: f.matched_text,
            fix: f.fix,
            provenance: f.provenance,
            origin: f.origin,
        }
    }
}
/// Counts for one reporting axis, independent of scoring.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = x_extensions)]
pub struct AiRegisterSummary {
    /// Findings.
    #[serde(deserialize_with = "whole")]
    #[schemars(with = "Count")]
    pub findings: usize,
    /// Errors.
    #[serde(deserialize_with = "whole")]
    #[schemars(with = "Count")]
    pub errors: usize,
    /// Warnings.
    #[serde(deserialize_with = "whole")]
    #[schemars(with = "Count")]
    pub warnings: usize,
    /// Findings per 100 words.
    pub per_100_words: Density,
}

/// Strong and weak AI-signal summaries.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = x_extensions)]
pub struct AiRegister {
    /// Strong signal.
    pub strong: AiRegisterSummary,
    /// Weak signal.
    pub weak: AiRegisterSummary,
}

/// One category rolled up across every linted document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = x_extensions)]
pub struct CategorySummary {
    /// Category: its bare id for the `core` plugin, `<plugin>:<category>` for another plugin.
    pub category: CategoryName,
    /// Findings.
    #[serde(deserialize_with = "whole")]
    #[schemars(with = "Count")]
    pub findings: usize,
    /// Errors.
    #[serde(deserialize_with = "whole")]
    #[schemars(with = "Count")]
    pub errors: usize,
    /// Warnings.
    #[serde(deserialize_with = "whole")]
    #[schemars(with = "Count")]
    pub warnings: usize,
    /// Suggestions.
    #[serde(deserialize_with = "whole")]
    #[schemars(with = "Count")]
    pub suggestions: usize,
    /// Findings per 100 words.
    pub per_100_words: Density,
    /// Score, 0 to 100.
    pub score: Score,
}

/// Every document rolled into one result. Densities use total words, not an average of
/// per-document densities.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = x_extensions)]
pub struct RunSummary {
    /// Documents linted.
    #[serde(deserialize_with = "whole")]
    #[schemars(with = "Count")]
    pub documents: usize,
    /// Total words.
    #[serde(deserialize_with = "whole")]
    #[schemars(with = "Count")]
    pub words: usize,
    /// Findings.
    #[serde(deserialize_with = "whole")]
    #[schemars(with = "Count")]
    pub findings: usize,
    /// Errors.
    #[serde(deserialize_with = "whole")]
    #[schemars(with = "Count")]
    pub errors: usize,
    /// Warnings.
    #[serde(deserialize_with = "whole")]
    #[schemars(with = "Count")]
    pub warnings: usize,
    /// Suggestions.
    #[serde(deserialize_with = "whole")]
    #[schemars(with = "Count")]
    pub suggestions: usize,
    /// Findings per 100 words.
    pub per_100_words: Density,
    /// Score, 0 to 100.
    pub score: Score,
    /// True when the run is complete and every document passed its gate. An incomplete run reports false.
    pub passed: bool,
    /// Per-category rollup.
    pub categories: Vec<CategorySummary>,
    /// AI register.
    pub ai_register: AiRegister,
    /// Prose axis.
    pub prose: AiRegisterSummary,
}

/// Where a genre choice came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
#[schemars(inline)]
pub enum GenreSource {
    /// Config, command line or front matter.
    Explicit,
    /// Genre signals.
    Detected,
    /// Fallback.
    Default,
}

/// One signal that led to the genre choice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = x_extensions)]
pub struct GenreReason {
    /// Kebab-case signal name, such as `front-matter` or `path-glob`.
    pub signal: KebabName,
    /// Detail.
    pub detail: String,
}

/// The genre applied to a document and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = x_extensions)]
pub struct GenreResult {
    /// Genre id.
    pub id: GenreRef,
    /// `explicit` came from config, the command line or front matter; `detected` from genre
    /// signals; `default` from the fallback.
    pub source: GenreSource,
    /// Reasons.
    pub reasons: Vec<GenreReason>,
}

/// Per-category result for one document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = x_extensions)]
pub struct CategoryScore {
    /// Category: its bare id for the `core` plugin, `<plugin>:<category>` for another plugin.
    pub category: CategoryName,
    /// Findings.
    #[serde(deserialize_with = "whole")]
    #[schemars(with = "Count")]
    pub findings: usize,
    /// Errors.
    #[serde(deserialize_with = "whole")]
    #[schemars(with = "Count")]
    pub errors: usize,
    /// Warnings.
    #[serde(deserialize_with = "whole")]
    #[schemars(with = "Count")]
    pub warnings: usize,
    /// Suggestions.
    #[serde(deserialize_with = "whole")]
    #[schemars(with = "Count")]
    pub suggestions: usize,
    /// Findings per 100 words.
    pub per_100_words: Density,
    /// Errors and warnings per 100 words: the figure the budget is checked against.
    pub gating_per_100_words: Density,
    /// Gating density limit, or null when the category has none.
    #[serde(deserialize_with = "required_nullable")]
    #[schemars(schema_with = "nullable_budget")]
    pub budget: Option<Density>,
    /// Score, 0 to 100.
    pub score: Score,
    /// Whether the budget is exceeded.
    pub over_budget: bool,
}

/// The pass or fail result for one document under its profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "GateWire", into = "GateWire")]
#[schemars(with = "GateWire")]
pub struct Gate {
    reasons: Vec<String>,
}

/// The pass or fail result for one document under its profile.
#[derive(Serialize, Deserialize, JsonSchema)]
#[schemars(
    rename = "Gate",
    transform = x_extensions,
    extend("allOf" = [
        if_then(
            &Value::from(json_schema!({"properties": {"passed": {"const": true}}})),
            &Value::from(json_schema!({"properties": {"reasons": {"maxItems": 0}}})),
        ),
        if_then(
            &Value::from(json_schema!({"properties": {"passed": {"const": false}}})),
            &Value::from(json_schema!({"properties": {"reasons": {"minItems": 1}}})),
        ),
    ])
)]
struct GateWire {
    /// Whether the document passed.
    passed: bool,
    /// Each failed threshold, named. Empty when passed.
    #[schemars(inner(length(min = 1)))]
    reasons: Vec<String>,
}

/// Why a [`Gate`] cannot exist.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum GateError {
    /// A failed gate names at least one reason.
    #[error("{}", crate::messages::ModelText::GateEmpty)]
    NoReasons,
    /// A reason is an empty string.
    #[error("{}", crate::messages::ModelText::GateEmptyReason)]
    EmptyReason,
    /// `passed` disagrees with the reasons.
    #[error("{}", crate::messages::gate_inconsistent(*.passed, *.count))]
    Mismatch {
        /// The `passed` value given.
        passed: bool,
        /// How many reasons came with it.
        count: usize,
    },
}

impl Gate {
    /// A gate that passed.
    #[must_use]
    pub const fn passed() -> Self {
        Self {
            reasons: Vec::new(),
        }
    }

    /// A gate that failed, naming each failed threshold.
    pub fn failed(reasons: Vec<String>) -> Result<Self, GateError> {
        if reasons.is_empty() {
            return Err(GateError::NoReasons);
        }
        if reasons.iter().any(String::is_empty) {
            return Err(GateError::EmptyReason);
        }
        Ok(Self { reasons })
    }

    /// Whether the document passed.
    #[must_use]
    pub fn is_passed(&self) -> bool {
        self.reasons.is_empty()
    }

    /// The failed thresholds; empty when passed.
    #[must_use]
    pub fn reasons(&self) -> &[String] {
        &self.reasons
    }
}

impl TryFrom<GateWire> for Gate {
    type Error = GateError;
    fn try_from(wire: GateWire) -> Result<Self, GateError> {
        if wire.passed != wire.reasons.is_empty() {
            return Err(GateError::Mismatch {
                passed: wire.passed,
                count: wire.reasons.len(),
            });
        }
        if wire.passed {
            Ok(Self::passed())
        } else {
            Self::failed(wire.reasons)
        }
    }
}

impl From<Gate> for GateWire {
    fn from(gate: Gate) -> Self {
        Self {
            passed: gate.reasons.is_empty(),
            reasons: gate.reasons,
        }
    }
}
/// How a scorer hook judged one document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum PluginScoreStatus {
    /// The scorer returned a score, and it is not under `min`, or no `min` is set.
    Scored,
    /// The score is under the configured `min`, so the document's gate fails.
    BelowMin,
    /// The scorer answered for the document with no score.
    Missing,
    /// The request failed, or its entry for the document was invalid.
    Failed,
}

/// The answer of one scorer hook for one document. A run with no scorer route writes none.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = x_extensions)]
pub struct PluginScore {
    /// The hook, as `<plugin>:<hook>`.
    pub hook: NonEmptyString,
    /// The score, a finite number of at least 0. Present only for `scored` and `below-min`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(transform = absent_not_null, extend("minimum" = 0))]
    pub score: Option<f64>,
    /// The configured threshold. Present only when the config sets one.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(transform = absent_not_null, extend("minimum" = 0))]
    pub min: Option<f64>,
    /// The outcome. The stable code for machines; gate reasons are message text.
    pub status: PluginScoreStatus,
}

/// The whole result for one linted file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = x_extensions)]
pub struct Document {
    /// File path.
    pub path: NonEmptyString,
    /// Profile name.
    pub profile: NonEmptyString,
    /// Genre.
    pub genre: GenreResult,
    /// Every text context found in the document, whether or not a finding fired in it.
    pub contexts_seen: Contexts,
    /// Config layers that applied to this document, lowest priority first.
    pub config_sources: Vec<ConfigSource>,
    /// Words.
    #[serde(deserialize_with = "whole")]
    #[schemars(with = "Count")]
    pub words: usize,
    /// Sentences.
    #[serde(deserialize_with = "whole")]
    #[schemars(with = "Count")]
    pub sentences: usize,
    /// Paragraphs.
    #[serde(deserialize_with = "whole")]
    #[schemars(with = "Count")]
    pub paragraphs: usize,
    /// Findings.
    pub findings: Vec<Finding>,
    /// Per-category scores.
    pub categories: Vec<CategoryScore>,
    /// Total findings.
    #[serde(deserialize_with = "whole")]
    #[schemars(with = "Count")]
    pub total_findings: usize,
    /// Errors.
    #[serde(deserialize_with = "whole")]
    #[schemars(with = "Count")]
    pub errors: usize,
    /// Warnings.
    #[serde(deserialize_with = "whole")]
    #[schemars(with = "Count")]
    pub warnings: usize,
    /// Suggestions.
    #[serde(deserialize_with = "whole")]
    #[schemars(with = "Count")]
    pub suggestions: usize,
    /// Findings per 100 words.
    pub per_100_words: Density,
    /// Score, 0 to 100.
    pub score: Score,
    /// Gate result.
    pub gate: Gate,
    /// What did not run, and why. A skipped check must never read as a pass.
    pub unchecked: Vec<Notice>,
    /// AI register.
    pub ai_register: AiRegister,
    /// Prose axis.
    pub prose: AiRegisterSummary,
    /// One entry per scorer route of the config, in config order. Absent when the config routes
    /// no scorer, so such a report matches one from 3.0.0.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(transform = absent_not_null)]
    pub plugin_scores: Option<Vec<PluginScore>>,
    /// The `max_total_per_100_words` warning budget that applied, for the text format's
    /// budget line. Never serialized, so a report read back from JSON has none.
    #[serde(skip)]
    #[schemars(skip)]
    pub warning_budget: Option<f64>,
    /// The weighted count of the findings the warning budget gates, unrounded: 1 for each error
    /// and 0.5 for each warning in a category with a non-zero weight. The gate compares this
    /// count per 100 words with `warning_budget`, and the text format's budget line shows the
    /// same ratio. Never serialized, so a report read back from JSON has 0.
    #[serde(skip)]
    #[schemars(skip)]
    pub gated_weight: f64,
}

/// The `slopvac lint --format json` payload. Spec: docs/contract/lint-report.md. Keys starting
/// with `x-` are ignored by consumers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = x_extensions)]
pub struct Report {
    /// Always 3.
    pub schema_version: SchemaVersion,
    /// Version of the tool that wrote the report. Not a schema version.
    pub slopvac_version: NonEmptyString,
    /// Run summary.
    pub summary: RunSummary,
    /// Documents.
    pub documents: Vec<Document>,
    /// Run-level facts a reader needs, such as skipped files or checks that did not run. Always
    /// present; empty when there is nothing to say.
    pub notices: Vec<Notice>,
}
