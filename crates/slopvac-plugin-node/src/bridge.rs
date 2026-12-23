//! The safe half of the binding: the hook traits of the driver, implemented over one call into
//! JavaScript, and the JSON shapes that cross that call.
//!
//! Text spans cross in JavaScript string indices; [`crate::offsets`] converts them.
//!
//! A [`JsHook`] sends each handler call to a [`Dispatch`] as a [`Request`]: the hook's index
//! in the plugin's list, the JSON of its input, and for a binary document its decoded bytes.
//! The dispatch answers with the JSON of the handler's result or of the error it threw. A
//! result that does not have the shape of its hook kind, and any failure of the call itself,
//! become `internal-error`, as a panicking handler does in the Rust SDK.

use std::sync::Arc;

use crate::offsets;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use slopvac_plugin::{
    BinaryBudget, BinaryDocument, BinaryError, BinaryExtractor, BinaryOutcome, BinarySegment,
    BinaryUnsupported, Completion, Context, Document, Edit, Extractor, Finding, Fixer, HookError,
    Item, Plugin, Provider, Recipe, RecipeFile, Rendered, Reporter, Scorer, Segment, SegmentKind,
    SetupError, Span, Tag, Tagger, Task,
};

/// One handler call, as the dispatch receives it.
#[derive(Debug)]
pub(crate) struct Request {
    /// The index of the hook in [`Config::hooks`].
    pub(crate) hook: u32,
    /// The JSON of the handler's input.
    pub(crate) payload: String,
    /// The decoded bytes of a binary document, `None` for the other kinds.
    pub(crate) bytes: Option<Vec<u8>>,
    /// The handler's view of its request.
    pub(crate) ctx: Context,
}

/// How a handler call ended, as JSON text from JavaScript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Answer {
    /// The JSON of the handler's result.
    Resolved(String),
    /// The JSON of the error the handler threw (`Thrown`).
    Rejected(String),
    /// The call never reached JavaScript or JavaScript dropped it.
    Lost,
}

/// The one way into JavaScript. The addon implements it over a thread-safe function; the
/// tests implement it in Rust.
pub(crate) trait Dispatch: Send + Sync + 'static {
    /// Run the handler of `request` and wait for its answer. It is called on a driver worker
    /// thread, never on the JavaScript thread.
    fn call(&self, request: Request) -> Answer;
}

/// The plugin the JavaScript side declares: what `Plugin::new` and its builder methods take.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Config {
    /// The plugin name.
    pub(crate) name: String,
    /// The plugin version.
    pub(crate) version: String,
    /// Whether the plugin may open connections.
    #[serde(default)]
    pub(crate) network: bool,
    /// Required features.
    #[serde(default)]
    pub(crate) required_features: Vec<String>,
    /// Optional features.
    #[serde(default)]
    pub(crate) optional_features: Vec<String>,
    /// `maxInFlight`, 1 to 16.
    pub(crate) max_in_flight: Option<usize>,
    /// `maxMessageBytes`.
    pub(crate) max_message_bytes: Option<u64>,
    /// `maxBatchDocuments`.
    pub(crate) max_batch_documents: Option<usize>,
    /// The hooks, in the order the dispatch indexes them.
    pub(crate) hooks: Vec<HookConfig>,
}

/// One hook of a [`Config`].
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) enum HookConfig {
    /// A tagger and its tags.
    Tagger {
        /// The hook id.
        id: String,
        /// The context tags it emits.
        tags: Vec<String>,
    },
    /// An extractor and its suffixes.
    Extractor {
        /// The hook id.
        id: String,
        /// The file suffixes.
        suffixes: Vec<String>,
    },
    /// A fixer.
    Fixer {
        /// The hook id.
        id: String,
    },
    /// A scorer.
    Scorer {
        /// The hook id.
        id: String,
    },
    /// A reporter.
    Reporter {
        /// The hook id.
        id: String,
    },
    /// A provider.
    Provider {
        /// The hook id.
        id: String,
    },
    /// A recipe and its harnesses.
    Recipe {
        /// The hook id.
        id: String,
        /// The harnesses.
        harnesses: Vec<String>,
    },
    /// A binary extractor and its formats.
    BinaryExtractor {
        /// The hook id.
        id: String,
        /// The format ids.
        formats: Vec<String>,
    },
}

fn strs(list: &[String]) -> Vec<&str> {
    list.iter().map(String::as_str).collect()
}

/// Build the driver's plugin for `config`, each hook calling `dispatch`.
///
/// # Errors
/// The [`SetupError`] of the first value the builder refuses.
pub(crate) fn plugin(config: &Config, dispatch: &Arc<dyn Dispatch>) -> Result<Plugin, SetupError> {
    let mut p = Plugin::new(&config.name, &config.version)?.network(config.network);
    for f in &config.required_features {
        p = p.require_feature(f)?;
    }
    for f in &config.optional_features {
        p = p.optional_feature(f)?;
    }
    if let Some(n) = config.max_in_flight {
        p = p.max_in_flight(n)?;
    }
    if let Some(n) = config.max_message_bytes {
        p = p.max_message_bytes(n)?;
    }
    if let Some(n) = config.max_batch_documents {
        p = p.max_batch_documents(n)?;
    }
    for (index, hook) in (0u32..).zip(&config.hooks) {
        let js = JsHook {
            index,
            dispatch: Arc::clone(dispatch),
        };
        p = match hook {
            HookConfig::Tagger { id, tags } => p.tagger(id, &strs(tags), js)?,
            HookConfig::Extractor { id, suffixes } => p.extractor(id, &strs(suffixes), js)?,
            HookConfig::Fixer { id } => p.fixer(id, js)?,
            HookConfig::Scorer { id } => p.scorer(id, js)?,
            HookConfig::Reporter { id } => p.reporter(id, js)?,
            HookConfig::Provider { id } => p.provider(id, js)?,
            HookConfig::Recipe { id, harnesses } => p.recipe(id, &strs(harnesses), js)?,
            HookConfig::BinaryExtractor { id, formats } => {
                p.binary_extractor(id, &strs(formats), js)?
            }
        };
    }
    Ok(p)
}

/// A hook whose handler is a JavaScript function.
pub(crate) struct JsHook {
    index: u32,
    dispatch: Arc<dyn Dispatch>,
}

/// The error a handler threw, as the JavaScript side encodes it.
#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
enum Thrown {
    DocumentInvalid {
        message: String,
    },
    Plugin {
        code: i64,
        #[serde(rename = "slopvacCode")]
        slopvac_code: String,
        message: String,
    },
    Cancelled,
    VariantUnsupported,
    Encrypted,
    Malformed,
    Budget {
        budget: WireBudget,
        limit: u64,
    },
    /// Anything else the handler threw.
    Internal,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum WireBudget {
    Segments,
    Part,
    Locator,
    Text,
    InFlight,
}

impl From<WireBudget> for BinaryBudget {
    fn from(b: WireBudget) -> Self {
        match b {
            WireBudget::Segments => Self::Segments,
            WireBudget::Part => Self::Part,
            WireBudget::Locator => Self::Locator,
            WireBudget::Text => Self::Text,
            WireBudget::InFlight => Self::InFlight,
        }
    }
}

/// The `internal-error` a malformed answer gets: a plugin code outside -32050 to -32099,
/// which the driver turns into `internal-error` without the handler's message.
fn internal() -> HookError {
    HookError::plugin(0, "internal-error", "")
}

/// End a binary-extractor call that has no per-document answer: a stray throw or a result
/// of the wrong shape. [`BinaryError`] has no `internal-error` variant, so the call unwinds,
/// and the driver answers the request `internal-error`, as for a panicking Rust handler. It
/// resumes an unwind instead of panicking, so no panic hook writes to standard error.
fn fail_request() -> ! {
    std::panic::resume_unwind(Box::new(()))
}

impl From<Thrown> for HookError {
    fn from(t: Thrown) -> Self {
        match t {
            Thrown::DocumentInvalid { message } => Self::document_invalid(message),
            Thrown::Plugin {
                code,
                slopvac_code,
                message,
            } => Self::plugin(code, slopvac_code, message),
            Thrown::Cancelled => Self::Cancelled,
            _ => internal(),
        }
    }
}

impl From<Thrown> for BinaryError {
    fn from(t: Thrown) -> Self {
        match t {
            Thrown::VariantUnsupported => Self::VariantUnsupported,
            Thrown::Encrypted => Self::Encrypted,
            Thrown::Malformed => Self::Malformed,
            Thrown::Budget { budget, limit } => Self::Budget {
                budget: budget.into(),
                limit,
            },
            Thrown::Cancelled => Self::Cancelled,
            _ => fail_request(),
        }
    }
}

impl JsHook {
    /// Call the handler and decode its result as `T`, or its throw as `E`.
    fn call<T, E>(
        &self,
        payload: &impl Serialize,
        bytes: Option<Vec<u8>>,
        ctx: &Context,
        broken: impl Fn() -> E,
    ) -> Result<T, E>
    where
        T: for<'de> Deserialize<'de>,
        E: From<Thrown>,
    {
        let answer = self.dispatch.call(Request {
            hook: self.index,
            // Serializing these borrowed shapes cannot fail: every key is a string.
            payload: serde_json::to_string(payload).unwrap_or_default(),
            bytes,
            ctx: ctx.clone(),
        });
        match answer {
            Answer::Resolved(json) => serde_json::from_str(&json).map_err(|_| broken()),
            Answer::Rejected(json) => {
                Err(serde_json::from_str::<Thrown>(&json).map_or_else(|_| broken(), E::from))
            }
            Answer::Lost => Err(broken()),
        }
    }
}

/// A text document as the handler gets it (`PluginDocument`).
#[derive(Serialize)]
struct DocumentIn<'a> {
    id: &'a str,
    text: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    media_type: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<&'a str>,
}

impl<'a> From<&'a Document> for DocumentIn<'a> {
    fn from(doc: &'a Document) -> Self {
        Self {
            id: &doc.id,
            text: &doc.text,
            media_type: doc.media_type.as_deref(),
            path: doc.path.as_deref(),
        }
    }
}

/// A finding as the handler gets it, its span in string indices.
#[derive(Serialize)]
struct FindingIn<'a> {
    rule: &'a str,
    severity: &'a str,
    span: Span,
    message: &'a str,
}

/// The input of a tagger, extractor, fixer or scorer call.
#[derive(Serialize)]
struct TextIn<'a> {
    document: DocumentIn<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    findings: Option<Vec<FindingIn<'a>>>,
}

/// The input of a reporter or recipe call: the report or the harness, and the options.
#[derive(Serialize)]
struct OptionsIn<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    report: Option<&'a Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    harness: Option<&'a str>,
    options: &'a Map<String, Value>,
}

/// One provider item as the handler gets it.
#[derive(Serialize)]
struct ItemIn<'a> {
    id: &'a str,
    text: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    instruction: Option<&'a str>,
}

/// The input of a provider call.
#[derive(Serialize)]
struct ProviderIn<'a> {
    item: ItemIn<'a>,
    task: &'static str,
    model: &'a str,
}

/// A binary document as the handler gets it, without its bytes, which travel apart.
#[derive(Serialize)]
struct BinaryDocumentIn<'a> {
    id: &'a str,
    format: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    media_type: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<&'a str>,
}

/// The input of a binary-extractor call.
#[derive(Serialize)]
struct BinaryIn<'a> {
    document: BinaryDocumentIn<'a>,
}

fn text_in<'a>(doc: &'a Document, found: Option<&'a [Finding]>) -> TextIn<'a> {
    TextIn {
        document: doc.into(),
        findings: found.map(|f| findings(&doc.text, f)),
    }
}

/// The findings of `text` for JavaScript, their spans in string indices.
fn findings<'a>(text: &str, findings: &'a [Finding]) -> Vec<FindingIn<'a>> {
    let bytes: Vec<u64> = findings
        .iter()
        .flat_map(|f| [f.span.start, f.span.end])
        .collect();
    let units = offsets::units_of(text, &bytes);
    findings
        .iter()
        .zip(units.as_chunks::<2>().0)
        .map(|(f, &[start, end])| FindingIn {
            rule: &f.rule,
            severity: &f.severity,
            span: Span::new(start, end),
            message: &f.message,
        })
        .collect()
}

/// The byte spans of `spans`, string indices into `text`.
fn byte_spans(text: &str, spans: impl Iterator<Item = Span>) -> Vec<Span> {
    let units: Vec<u64> = spans.flat_map(|s| [s.start, s.end]).collect();
    offsets::bytes_of(text, &units)
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&[start, end]| Span::new(start, end))
        .collect()
}

#[derive(Deserialize)]
struct WireTag {
    kind: String,
    span: Span,
    confidence: f64,
    #[serde(default)]
    evidence: String,
}

#[derive(Deserialize)]
struct WireSegment {
    span: Span,
    context: String,
    text: Option<String>,
}

#[derive(Deserialize)]
struct WireEdit {
    finding: usize,
    span: Span,
    text: String,
}

#[derive(Deserialize)]
struct WireRendered {
    output: String,
    media_type: Option<String>,
}

#[derive(Deserialize)]
struct WireCompletion {
    text: String,
    model: String,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "kebab-case")]
enum WireRecipeFile {
    Write { path: String, content: String },
    Merge { path: String, content: String },
    Remove { path: String },
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
enum WireKind {
    Resource,
    Element,
}

#[derive(Deserialize)]
struct WireBinarySegment {
    part: String,
    locator: String,
    span: Span,
    text: String,
    context: String,
    role: String,
    kind: Option<WireKind>,
}

#[derive(Deserialize)]
struct WireUnsupported {
    part: String,
    locator: Option<String>,
    media_type: Option<String>,
}

#[derive(Deserialize)]
#[serde(tag = "outcome", rename_all = "kebab-case")]
enum WireOutcome {
    Extracted {
        segments: Vec<WireBinarySegment>,
        #[serde(default)]
        unsupported: Vec<WireUnsupported>,
    },
    Empty {
        #[serde(default)]
        unsupported: Vec<WireUnsupported>,
    },
    NoSource,
}

fn unsupported(list: Vec<WireUnsupported>) -> Vec<BinaryUnsupported> {
    list.into_iter()
        .map(|u| {
            let mut out = BinaryUnsupported::new(u.part);
            if let Some(l) = u.locator {
                out = out.with_locator(l);
            }
            if let Some(m) = u.media_type {
                out = out.with_media_type(m);
            }
            out
        })
        .collect()
}

impl From<WireOutcome> for BinaryOutcome {
    fn from(o: WireOutcome) -> Self {
        match o {
            WireOutcome::Extracted {
                segments,
                unsupported: skipped,
            } => Self::Extracted {
                segments: segments
                    .into_iter()
                    .map(|s| {
                        let seg = BinarySegment::new(
                            s.part, s.locator, s.span, s.text, s.context, s.role,
                        );
                        match s.kind {
                            Some(WireKind::Resource) => seg.with_kind(SegmentKind::Resource),
                            Some(WireKind::Element) => seg.with_kind(SegmentKind::Element),
                            None => seg,
                        }
                    })
                    .collect(),
                unsupported: unsupported(skipped),
            },
            WireOutcome::Empty {
                unsupported: skipped,
            } => Self::Empty {
                unsupported: unsupported(skipped),
            },
            WireOutcome::NoSource => Self::NoSource,
        }
    }
}

fn task(task: Task) -> &'static str {
    match task {
        Task::FactCheck => "fact-check",
        Task::Update => "update",
        _ => "rewrite",
    }
}

impl Tagger for JsHook {
    fn tag(&self, doc: &Document, ctx: &Context) -> Result<Vec<Tag>, HookError> {
        let tags: Vec<WireTag> = self.call(&text_in(doc, None), None, ctx, internal)?;
        let spans = byte_spans(&doc.text, tags.iter().map(|t| t.span));
        Ok(tags
            .into_iter()
            .zip(spans)
            .map(|(t, span)| Tag::new(t.kind, span, t.confidence, t.evidence))
            .collect())
    }
}

impl Extractor for JsHook {
    fn extract(&self, doc: &Document, ctx: &Context) -> Result<Vec<Segment>, HookError> {
        let segments: Vec<WireSegment> = self.call(&text_in(doc, None), None, ctx, internal)?;
        let spans = byte_spans(&doc.text, segments.iter().map(|s| s.span));
        Ok(segments
            .into_iter()
            .zip(spans)
            .map(|(s, span)| {
                let seg = Segment::new(span, s.context);
                match s.text {
                    Some(t) => seg.with_text(t),
                    None => seg,
                }
            })
            .collect())
    }
}

impl Fixer for JsHook {
    fn fix(
        &self,
        doc: &Document,
        found: &[Finding],
        ctx: &Context,
    ) -> Result<Vec<Edit>, HookError> {
        let payload = text_in(doc, Some(found));
        let edits: Vec<WireEdit> = self.call(&payload, None, ctx, internal)?;
        let spans = byte_spans(&doc.text, edits.iter().map(|e| e.span));
        Ok(edits
            .into_iter()
            .zip(spans)
            .map(|(e, span)| Edit::new(e.finding, span, e.text))
            .collect())
    }
}

impl Scorer for JsHook {
    fn score(&self, doc: &Document, found: &[Finding], ctx: &Context) -> Result<f64, HookError> {
        let payload = text_in(doc, Some(found));
        self.call(&payload, None, ctx, internal)
    }
}

impl Reporter for JsHook {
    fn render(
        &self,
        report: &Value,
        options: &Map<String, Value>,
        ctx: &Context,
    ) -> Result<Rendered, HookError> {
        let payload = OptionsIn {
            report: Some(report),
            harness: None,
            options,
        };
        let r: WireRendered = self.call(&payload, None, ctx, internal)?;
        let rendered = Rendered::new(r.output);
        Ok(match r.media_type {
            Some(m) => rendered.with_media_type(m),
            None => rendered,
        })
    }
}

impl Provider for JsHook {
    fn complete(
        &self,
        item: &Item,
        t: Task,
        model: &str,
        ctx: &Context,
    ) -> Result<Completion, HookError> {
        let payload = ProviderIn {
            item: ItemIn {
                id: &item.id,
                text: &item.text,
                instruction: item.instruction.as_deref(),
            },
            task: task(t),
            model,
        };
        let c: WireCompletion = self.call(&payload, None, ctx, internal)?;
        Ok(Completion::new(c.text, c.model))
    }
}

impl Recipe for JsHook {
    fn plan(
        &self,
        harness: &str,
        options: &Map<String, Value>,
        ctx: &Context,
    ) -> Result<Vec<RecipeFile>, HookError> {
        let payload = OptionsIn {
            report: None,
            harness: Some(harness),
            options,
        };
        let files: Vec<WireRecipeFile> = self.call(&payload, None, ctx, internal)?;
        Ok(files
            .into_iter()
            .map(|f| match f {
                WireRecipeFile::Write { path, content } => RecipeFile::write(path, content),
                WireRecipeFile::Merge { path, content } => RecipeFile::merge(path, content),
                WireRecipeFile::Remove { path } => RecipeFile::remove(path),
            })
            .collect())
    }
}

impl BinaryExtractor for JsHook {
    fn extract(&self, doc: &BinaryDocument, ctx: &Context) -> Result<BinaryOutcome, BinaryError> {
        let payload = BinaryIn {
            document: BinaryDocumentIn {
                id: &doc.id,
                format: &doc.format,
                media_type: doc.media_type.as_deref(),
                path: doc.path.as_deref(),
            },
        };
        let outcome: WireOutcome =
            self.call(&payload, Some(doc.bytes.clone()), ctx, || -> BinaryError {
                fail_request()
            })?;
        Ok(outcome.into())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// A dispatch that records each request's payload and gives one fixed answer.
    struct Fixed {
        answer: Answer,
        seen: Mutex<Vec<String>>,
    }

    fn hook(answer: Answer) -> (JsHook, Arc<Fixed>) {
        let fixed = Arc::new(Fixed {
            answer,
            seen: Mutex::new(Vec::new()),
        });
        let dispatch: Arc<dyn Dispatch> = Arc::clone(&fixed) as Arc<dyn Dispatch>;
        (JsHook { index: 0, dispatch }, fixed)
    }

    impl Dispatch for Fixed {
        fn call(&self, request: Request) -> Answer {
            self.seen.lock().unwrap().push(request.payload);
            self.answer.clone()
        }
    }

    fn resolved(json: &str) -> Answer {
        Answer::Resolved(json.to_owned())
    }

    #[test]
    fn a_tag_span_in_string_indices_becomes_a_byte_span() {
        let (js, _) = hook(resolved(
            r#"[{"kind":"code","span":{"start":1,"end":4},"confidence":1,"evidence":"fence"}]"#,
        ));
        let tags = js
            .tag(&Document::new("d", "é```"), &Context::for_test())
            .unwrap();
        assert_eq!(tags[0].span, Span::new(2, 5));
    }

    #[test]
    fn a_finding_reaches_the_handler_in_string_indices() {
        let (js, fixed) = hook(resolved("[]"));
        let finding = Finding::new("core:x", "warning", Span::new(2, 5), "m");
        js.fix(
            &Document::new("d", "é```"),
            &[finding],
            &Context::for_test(),
        )
        .unwrap();
        let payload: Value = serde_json::from_str(&fixed.seen.lock().unwrap()[0]).unwrap();
        let span = &payload["findings"][0]["span"];
        assert_eq!(
            (span["start"].as_u64(), span["end"].as_u64()),
            (Some(1), Some(4))
        );
    }

    #[test]
    fn a_thrown_document_invalid_fails_the_document_with_its_message() {
        let (js, _) = hook(Answer::Rejected(
            r#"{"kind":"document-invalid","message":"NUL"}"#.to_owned(),
        ));
        let err = js
            .tag(&Document::new("d", "x"), &Context::for_test())
            .unwrap_err();
        assert_eq!(err, HookError::document_invalid("NUL"));
    }

    #[test]
    fn a_stray_throw_a_lost_call_and_a_misshapen_result_are_internal_errors() {
        for answer in [
            Answer::Rejected(r#"{"kind":"internal"}"#.to_owned()),
            Answer::Lost,
            resolved(r#"{"not":"a list"}"#),
            resolved(""),
        ] {
            let (js, _) = hook(answer);
            let err = js
                .tag(&Document::new("d", "x"), &Context::for_test())
                .unwrap_err();
            assert_eq!(err, internal());
        }
    }

    #[test]
    fn a_thrown_budget_fails_the_binary_document_with_that_budget() {
        let (js, _) = hook(Answer::Rejected(
            r#"{"kind":"budget","budget":"segments","limit":3}"#.to_owned(),
        ));
        let doc = BinaryDocument::new("d", "docx", vec![1]);
        let err = BinaryExtractor::extract(&js, &doc, &Context::for_test()).unwrap_err();
        assert_eq!(
            err,
            BinaryError::Budget {
                budget: BinaryBudget::Segments,
                limit: 3
            }
        );
    }

    #[test]
    fn a_stray_throw_in_a_binary_extractor_unwinds_to_the_driver() {
        let (js, _) = hook(Answer::Rejected(r#"{"kind":"internal"}"#.to_owned()));
        let doc = BinaryDocument::new("d", "docx", vec![1]);
        let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            BinaryExtractor::extract(&js, &doc, &Context::for_test())
        }));
        assert!(unwound.is_err());
    }

    #[test]
    fn a_config_with_an_unknown_field_is_refused() {
        let config = r#"{"name":"p","version":"1","hooks":[],"maxInFlite":2}"#;
        assert!(serde_json::from_str::<Config>(config).is_err());
    }

    #[test]
    fn the_driver_refuses_an_invalid_hook_id_from_the_config() {
        let config: Config = serde_json::from_str(
            r#"{"name":"p","version":"1","hooks":[{"kind":"fixer","id":"Bad"}]}"#,
        )
        .unwrap();
        let (js, _) = hook(Answer::Lost);
        let err = plugin(&config, &js.dispatch).unwrap_err();
        assert_eq!(
            err,
            SetupError::InvalidHookId {
                id: "Bad".to_owned()
            }
        );
    }
}
