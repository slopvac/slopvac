//! The values a hook receives and returns, and one trait per hook kind.
//!
//! Each trait has a blanket implementation for a closure of the same shape, so a plugin can
//! pass either a type or a function to the [`Plugin`](crate::Plugin) builder. Handlers run on
//! their own threads and must be `Send + Sync`. Cancellation is cooperative: a handler that
//! wants to stop early reads [`Context::is_cancelled`]; the driver answers a cancelled request
//! without waiting for it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use thiserror::Error;

use crate::reply::Span;

/// One UTF-8 document of a tagger, extractor, fixer or scorer request (`PluginDocument`).
///
/// Spans are byte ranges into [`text`](Self::text) (plugin-protocol.md section 5.4).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Document {
    /// The id the result entry echoes. The driver writes it; a handler never needs it.
    pub id: String,
    /// The document text.
    pub text: String,
    /// The media type the host sent, if any.
    pub media_type: Option<String>,
    /// The path relative to the project root, only with the `document-path` feature granted.
    pub path: Option<String>,
}

impl Document {
    /// A document, as the driver builds it from a request. Tests of a handler use it too.
    #[must_use]
    pub fn new(id: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            media_type: None,
            path: None,
        }
    }
}

/// A finding the user selected, sent to a fixer or a scorer (`PluginFinding`).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Finding {
    /// The rule id.
    pub rule: String,
    /// The severity.
    pub severity: String,
    /// Where the finding lies in the document text. The driver checks it is inside the text.
    pub span: Span,
    /// The finding message.
    pub message: String,
}

impl Finding {
    /// A finding, as the driver builds it from a request.
    #[must_use]
    pub fn new(
        rule: impl Into<String>,
        severity: impl Into<String>,
        span: Span,
        message: impl Into<String>,
    ) -> Self {
        Self {
            rule: rule.into(),
            severity: severity.into(),
            span,
            message: message.into(),
        }
    }
}

/// A context tag from a tagger.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[non_exhaustive]
pub struct Tag {
    /// The tag, a kebab-case name.
    pub kind: String,
    /// The tagged range.
    pub span: Span,
    /// How sure the tagger is, from 0 to 1.
    pub confidence: f64,
    /// A short note on why. The host does not show it.
    pub evidence: String,
}

impl Tag {
    /// A tag over `span`.
    #[must_use]
    pub fn new(
        kind: impl Into<String>,
        span: Span,
        confidence: f64,
        evidence: impl Into<String>,
    ) -> Self {
        Self {
            kind: kind.into(),
            span,
            confidence,
            evidence: evidence.into(),
        }
    }
}

/// A prose segment from an extractor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct Segment {
    /// The source range of the segment.
    pub span: Span,
    /// The context tag of the segment, a kebab-case name.
    pub context: String,
    /// Converted text, when it differs from the source.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

impl Segment {
    /// A segment whose text is the source range itself.
    #[must_use]
    pub fn new(span: Span, context: impl Into<String>) -> Self {
        Self {
            span,
            context: context.into(),
            text: None,
        }
    }

    /// The same segment with converted text.
    #[must_use]
    pub fn with_text(mut self, text: impl Into<String>) -> Self {
        self.text = Some(text.into());
        self
    }
}

/// An edit from a fixer. It names a selected finding and lies inside that finding's span.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct Edit {
    /// The index of the finding in the request's list.
    pub finding: usize,
    /// The replaced range.
    pub span: Span,
    /// The replacement text.
    pub text: String,
}

impl Edit {
    /// Replace `span` with `text` for the finding at `finding`.
    #[must_use]
    pub fn new(finding: usize, span: Span, text: impl Into<String>) -> Self {
        Self {
            finding,
            span,
            text: text.into(),
        }
    }
}

/// The output of a reporter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct Rendered {
    /// The rendered report.
    pub output: String,
    /// Its media type. The host ignores it.
    pub media_type: String,
}

impl Rendered {
    /// Plain text output.
    #[must_use]
    pub fn new(output: impl Into<String>) -> Self {
        Self {
            output: output.into(),
            media_type: "text/plain".to_owned(),
        }
    }

    /// The same output with another media type.
    #[must_use]
    pub fn with_media_type(mut self, media_type: impl Into<String>) -> Self {
        self.media_type = media_type.into();
        self
    }
}

/// One item of a provider request.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Item {
    /// The id the result entry echoes.
    pub id: String,
    /// The text to review.
    pub text: String,
    /// An extra instruction, if any.
    pub instruction: Option<String>,
}

impl Item {
    /// An item, as the driver builds it from a request.
    #[must_use]
    pub fn new(id: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            instruction: None,
        }
    }
}

/// The review task of a provider request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum Task {
    /// `fact-check`.
    FactCheck,
    /// `update`.
    Update,
    /// `rewrite`.
    Rewrite,
}

/// A provider's answer for one item.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Completion {
    /// The model's text.
    pub text: String,
    /// The name of the model that answered, as the provider reports it. Not empty.
    pub model: String,
}

impl Completion {
    /// An answer from `model`.
    #[must_use]
    pub fn new(text: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            model: model.into(),
        }
    }
}

/// What a recipe plan does with one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum RecipeAction {
    /// Write the content.
    Write,
    /// Merge the content into the file.
    Merge,
    /// Remove the file.
    Remove,
}

/// One file of a recipe plan. The path is relative to the project root (section 8.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct RecipeFile {
    /// The relative path.
    pub path: String,
    /// The action.
    pub action: RecipeAction,
    /// The content of a write or a merge.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
}

impl RecipeFile {
    /// Write `content` to `path`.
    #[must_use]
    pub fn write(path: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            action: RecipeAction::Write,
            content: Some(content.into()),
        }
    }

    /// Merge `content` into `path`.
    #[must_use]
    pub fn merge(path: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            action: RecipeAction::Merge,
            content: Some(content.into()),
        }
    }

    /// Remove `path`.
    #[must_use]
    pub fn remove(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            action: RecipeAction::Remove,
            content: None,
        }
    }
}

/// One binary document of a binary-extractor request (section 5.5.2). The driver has decoded
/// the base64 and checked the length.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct BinaryDocument {
    /// The id the result entry echoes.
    pub id: String,
    /// The format id, one the hook declared.
    pub format: String,
    /// The decoded file.
    pub bytes: Vec<u8>,
    /// The media type the host sent, if any.
    pub media_type: Option<String>,
    /// The path relative to the project root, only with the `document-path` feature granted.
    pub path: Option<String>,
}

impl BinaryDocument {
    /// A document, as the driver builds it from a request.
    #[must_use]
    pub fn new(id: impl Into<String>, format: impl Into<String>, bytes: Vec<u8>) -> Self {
        Self {
            id: id.into(),
            format: format.into(),
            bytes,
            media_type: None,
            path: None,
        }
    }
}

/// What a segment's locator names (section 5.5.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum SegmentKind {
    /// A container part.
    Resource,
    /// An XML element.
    Element,
}

/// A segment of extracted prose (`BinarySegment`, section 5.5.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct BinarySegment {
    /// The container member that holds the text.
    pub part: String,
    /// The place of the text, unique within the document's result.
    pub locator: String,
    /// Physical provenance: a byte range into the decoded file.
    pub span: Span,
    /// The extracted prose, at least one character.
    pub text: String,
    /// The context tag.
    pub context: String,
    /// The structural role, such as `body`.
    pub role: String,
    /// What the locator names.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<SegmentKind>,
}

impl BinarySegment {
    /// A segment with no `kind`.
    #[must_use]
    pub fn new(
        part: impl Into<String>,
        locator: impl Into<String>,
        span: Span,
        text: impl Into<String>,
        context: impl Into<String>,
        role: impl Into<String>,
    ) -> Self {
        Self {
            part: part.into(),
            locator: locator.into(),
            span,
            text: text.into(),
            context: context.into(),
            role: role.into(),
            kind: None,
        }
    }

    /// The same segment with a `kind`.
    #[must_use]
    pub fn with_kind(mut self, kind: SegmentKind) -> Self {
        self.kind = Some(kind);
        self
    }
}

/// Content the extractor skipped inside a document it read (`BinaryUnsupported`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct BinaryUnsupported {
    /// The skipped part.
    pub part: String,
    /// Where in the part, if narrower.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locator: Option<String>,
    /// The media type of the skipped content, if known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media_type: Option<String>,
}

impl BinaryUnsupported {
    /// A skipped part.
    #[must_use]
    pub fn new(part: impl Into<String>) -> Self {
        Self {
            part: part.into(),
            locator: None,
            media_type: None,
        }
    }

    /// The same entry with a locator.
    #[must_use]
    pub fn with_locator(mut self, locator: impl Into<String>) -> Self {
        self.locator = Some(locator.into());
        self
    }

    /// The same entry with a media type.
    #[must_use]
    pub fn with_media_type(mut self, media_type: impl Into<String>) -> Self {
        self.media_type = Some(media_type.into());
        self
    }
}

/// The outcome of a binary document the extractor read (section 5.5.4).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum BinaryOutcome {
    /// The file holds prose: one or more segments.
    Extracted {
        /// The segments in reading order.
        segments: Vec<BinarySegment>,
        /// Skipped content, if any.
        unsupported: Vec<BinaryUnsupported>,
    },
    /// A valid file with no prose.
    Empty {
        /// Skipped content, if any.
        unsupported: Vec<BinaryUnsupported>,
    },
    /// A valid container with no embedded source for the format.
    NoSource,
}

/// A breached budget of section 5.5.5.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum BinaryBudget {
    /// Segments per document.
    Segments,
    /// Part name length.
    Part,
    /// Locator length.
    Locator,
    /// Extracted text per document.
    Text,
    /// Request buffers in flight.
    InFlight,
}

/// Why a binary extractor read none of a document. Each variant is a per-document error; the
/// other documents of the request stand.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum BinaryError {
    /// `binary-input-declined` with reason `variant-unsupported`: a listed format in a variant
    /// the extractor does not handle. The driver declines an unknown format id itself.
    #[error("variant unsupported")]
    VariantUnsupported,
    /// `binary-encrypted`: the container is encrypted or protected by a password.
    #[error("encrypted")]
    Encrypted,
    /// `extract-malformed`: the bytes break the format.
    #[error("malformed")]
    Malformed,
    /// `extract-budget`: the extractor hit a limit.
    #[error("budget {budget:?} at {limit}")]
    Budget {
        /// The budget.
        budget: BinaryBudget,
        /// Its value, in the unit of section 5.5.5.
        limit: u64,
    },
    /// The handler failed for a reason of its own, such as an exception in a binding. The
    /// document gets `internal-error`, and the other documents of the request stand.
    #[error("hook failed")]
    Failed,
    /// The handler stopped after a cancel. The request is answered `request-cancelled`.
    #[error("request cancelled")]
    Cancelled,
}

/// Why a hook did not produce a result.
///
/// For a hook that works on documents or items, [`DocumentInvalid`](Self::DocumentInvalid)
/// and [`Plugin`](Self::Plugin) fail that one entry and the others stand (section 5.3). For a
/// reporter or a recipe they fail the request.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum HookError {
    /// `document-invalid`: the plugin cannot process this input.
    #[error("document invalid")]
    DocumentInvalid {
        /// The message on the wire. Messages are not an interface.
        message: String,
    },
    /// A plugin code from -32050 to -32099 with its own `slopvac_code` (section 10). The host
    /// treats it as `internal-error`. A code outside that range or a slug that is not
    /// kebab-case becomes `internal-error` here.
    #[error("plugin error {code}")]
    Plugin {
        /// The number.
        code: i64,
        /// The `slopvac_code`.
        slopvac_code: String,
        /// The message on the wire.
        message: String,
        /// The other members of `error.data`, sent as given. A `slopvac_code` member here
        /// gives way to [`slopvac_code`](Self::Plugin::slopvac_code).
        data: Map<String, Value>,
    },
    /// The handler stopped after a cancel. The request is answered `request-cancelled`.
    #[error("request cancelled")]
    Cancelled,
}

impl HookError {
    /// A `document-invalid` error.
    #[must_use]
    pub fn document_invalid(message: impl Into<String>) -> Self {
        Self::DocumentInvalid {
            message: message.into(),
        }
    }

    /// A plugin-defined error.
    #[must_use]
    pub fn plugin(code: i64, slopvac_code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::plugin_with_data(code, slopvac_code, message, Map::new())
    }

    /// A plugin-defined error with more members of `error.data` beside `slopvac_code`.
    #[must_use]
    pub fn plugin_with_data(
        code: i64,
        slopvac_code: impl Into<String>,
        message: impl Into<String>,
        data: Map<String, Value>,
    ) -> Self {
        Self::Plugin {
            code,
            slopvac_code: slopvac_code.into(),
            message: message.into(),
            data,
        }
    }
}

/// The view a handler gets of its request and the session.
#[derive(Debug, Clone)]
pub struct Context {
    request_id: u64,
    offline: bool,
    features: Arc<[String]>,
    cancelled: Arc<AtomicBool>,
}

impl Context {
    pub(crate) fn new(
        request_id: u64,
        offline: bool,
        features: Arc<[String]>,
        cancelled: Arc<AtomicBool>,
    ) -> Self {
        Self {
            request_id,
            offline,
            features,
            cancelled,
        }
    }

    /// A context for a handler test: request 1, online, no features, not cancelled.
    #[must_use]
    pub fn for_test() -> Self {
        Self::new(1, false, Arc::from([]), Arc::default())
    }

    /// The request id.
    #[must_use]
    pub fn request_id(&self) -> u64 {
        self.request_id
    }

    /// Whether the host runs in offline mode. A provider is never called then.
    #[must_use]
    pub fn offline(&self) -> bool {
        self.offline
    }

    /// Whether the host granted the feature `name`, such as `document-path`.
    #[must_use]
    pub fn has_feature(&self, name: &str) -> bool {
        self.features.iter().any(|f| f == name)
    }

    /// Whether the host cancelled this request. The driver has then answered it, or answers
    /// it with this handler's result, and a handler may return early.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}

/// A `tagger` hook: context tags for one document.
pub trait Tagger: Send + Sync + 'static {
    /// Tag one document.
    ///
    /// # Errors
    /// A [`HookError`] fails this document, or the request when cancelled.
    fn tag(&self, doc: &Document, ctx: &Context) -> Result<Vec<Tag>, HookError>;
}

impl<F> Tagger for F
where
    F: Fn(&Document, &Context) -> Result<Vec<Tag>, HookError> + Send + Sync + 'static,
{
    fn tag(&self, doc: &Document, ctx: &Context) -> Result<Vec<Tag>, HookError> {
        self(doc, ctx)
    }
}

/// An `extractor` hook: prose segments of one document, in source order.
pub trait Extractor: Send + Sync + 'static {
    /// Split one document.
    ///
    /// # Errors
    /// A [`HookError`] fails this document, or the request when cancelled.
    fn extract(&self, doc: &Document, ctx: &Context) -> Result<Vec<Segment>, HookError>;
}

impl<F> Extractor for F
where
    F: Fn(&Document, &Context) -> Result<Vec<Segment>, HookError> + Send + Sync + 'static,
{
    fn extract(&self, doc: &Document, ctx: &Context) -> Result<Vec<Segment>, HookError> {
        self(doc, ctx)
    }
}

/// A `fixer` hook: edits for the selected findings of one document.
pub trait Fixer: Send + Sync + 'static {
    /// Fix one document.
    ///
    /// # Errors
    /// A [`HookError`] fails this document, or the request when cancelled.
    fn fix(
        &self,
        doc: &Document,
        findings: &[Finding],
        ctx: &Context,
    ) -> Result<Vec<Edit>, HookError>;
}

impl<F> Fixer for F
where
    F: Fn(&Document, &[Finding], &Context) -> Result<Vec<Edit>, HookError> + Send + Sync + 'static,
{
    fn fix(
        &self,
        doc: &Document,
        findings: &[Finding],
        ctx: &Context,
    ) -> Result<Vec<Edit>, HookError> {
        self(doc, findings, ctx)
    }
}

/// A `scorer` hook: a finite score of 0 or more for one document.
pub trait Scorer: Send + Sync + 'static {
    /// Score one document.
    ///
    /// # Errors
    /// A [`HookError`] fails this document, or the request when cancelled.
    fn score(&self, doc: &Document, findings: &[Finding], ctx: &Context) -> Result<f64, HookError>;
}

impl<F> Scorer for F
where
    F: Fn(&Document, &[Finding], &Context) -> Result<f64, HookError> + Send + Sync + 'static,
{
    fn score(&self, doc: &Document, findings: &[Finding], ctx: &Context) -> Result<f64, HookError> {
        self(doc, findings, ctx)
    }
}

/// A `reporter` hook: render one lint report (schema version 3) as text.
pub trait Reporter: Send + Sync + 'static {
    /// Render the report.
    ///
    /// # Errors
    /// A [`HookError`] fails the request.
    fn render(
        &self,
        report: &Value,
        options: &Map<String, Value>,
        ctx: &Context,
    ) -> Result<Rendered, HookError>;
}

impl<F> Reporter for F
where
    F: Fn(&Value, &Map<String, Value>, &Context) -> Result<Rendered, HookError>
        + Send
        + Sync
        + 'static,
{
    fn render(
        &self,
        report: &Value,
        options: &Map<String, Value>,
        ctx: &Context,
    ) -> Result<Rendered, HookError> {
        self(report, options, ctx)
    }
}

/// A `provider` hook: a model's answer for one item. The driver refuses the request with
/// `offline` before it calls the hook in offline mode (P16).
pub trait Provider: Send + Sync + 'static {
    /// Complete one item.
    ///
    /// # Errors
    /// A [`HookError`] fails this item, or the request when cancelled.
    fn complete(
        &self,
        item: &Item,
        task: Task,
        model: &str,
        ctx: &Context,
    ) -> Result<Completion, HookError>;
}

impl<F> Provider for F
where
    F: Fn(&Item, Task, &str, &Context) -> Result<Completion, HookError> + Send + Sync + 'static,
{
    fn complete(
        &self,
        item: &Item,
        task: Task,
        model: &str,
        ctx: &Context,
    ) -> Result<Completion, HookError> {
        self(item, task, model, ctx)
    }
}

/// A `recipe` hook: the plan of files that set up a harness. It writes nothing itself.
pub trait Recipe: Send + Sync + 'static {
    /// Plan the files.
    ///
    /// # Errors
    /// A [`HookError`] fails the request.
    fn plan(
        &self,
        harness: &str,
        options: &Map<String, Value>,
        ctx: &Context,
    ) -> Result<Vec<RecipeFile>, HookError>;
}

impl<F> Recipe for F
where
    F: Fn(&str, &Map<String, Value>, &Context) -> Result<Vec<RecipeFile>, HookError>
        + Send
        + Sync
        + 'static,
{
    fn plan(
        &self,
        harness: &str,
        options: &Map<String, Value>,
        ctx: &Context,
    ) -> Result<Vec<RecipeFile>, HookError> {
        self(harness, options, ctx)
    }
}

/// A `binary-extractor` hook: the prose of one binary document (section 5.5).
pub trait BinaryExtractor: Send + Sync + 'static {
    /// Read one document.
    ///
    /// # Errors
    /// A [`BinaryError`] fails this document, or the request when cancelled.
    fn extract(&self, doc: &BinaryDocument, ctx: &Context) -> Result<BinaryOutcome, BinaryError>;
}

impl<F> BinaryExtractor for F
where
    F: Fn(&BinaryDocument, &Context) -> Result<BinaryOutcome, BinaryError> + Send + Sync + 'static,
{
    fn extract(&self, doc: &BinaryDocument, ctx: &Context) -> Result<BinaryOutcome, BinaryError> {
        self(doc, ctx)
    }
}
