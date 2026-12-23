//! The hook kinds: params decoding, handler calls, output checks and result bodies
//! (plugin-protocol.md sections 5.1 to 5.5).
//!
//! A handler never sees a document id: the driver walks the batch, calls the handler once per
//! document or item, and writes the id itself (H10). A document whose output breaks a rule
//! gets an `internal-error` entry, and the other documents of the batch stand (section 5.3).
//! A binary budget breach fails its document with `extract-budget` instead (section 5.5.5).
//! Output that breaks a rule of a reporter, provider or recipe fails the request.

use std::collections::HashSet;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::binary::{
    BudgetName, ExtractionError, ReadOutcome, SegmentFields, UnsupportedFields, check_extraction,
};
use crate::hooks;
use crate::limits::{MAX_EDITS_PER_DOCUMENT, MAX_INSERTED_BYTES};
use crate::output_rule::OutputRule;
use crate::reply::{ReplyError, Span};
use crate::strict::Overflow;
use crate::typed::from_value;

use super::api::{
    BinaryBudget, BinaryDocument, BinaryExtractor, BinaryOutcome, BinarySegment, BinaryUnsupported,
    Context, Document, Edit, Extractor, Finding, Fixer, HookError, Item, Provider, Recipe,
    RecipeAction, RecipeFile, Reporter, Scorer, SegmentKind, Tag, Tagger, Task,
};
use super::base64;
use super::wire::{
    BAD_PARAMS, DocKey, Entry, EntryBody, ErrorObject, HOOK_FAILED, ItemKey, OUTPUT_INVALID,
    Results, success_body,
};

/// The hook kinds of protocol v1.
pub(crate) use crate::protocol::HookKind as Kind;

/// A registered handler.
pub(crate) enum Handler {
    Tagger(Box<dyn Tagger>),
    Extractor(Box<dyn Extractor>),
    Reporter(Box<dyn Reporter>),
    Fixer(Box<dyn Fixer>),
    Scorer(Box<dyn Scorer>),
    Provider(Box<dyn Provider>),
    Recipe(Box<dyn Recipe>),
    BinaryExtractor(Box<dyn BinaryExtractor>),
}

impl Handler {
    pub(crate) fn kind(&self) -> Kind {
        match self {
            Self::Tagger(_) => Kind::Tagger,
            Self::Extractor(_) => Kind::Extractor,
            Self::Reporter(_) => Kind::Reporter,
            Self::Fixer(_) => Kind::Fixer,
            Self::Scorer(_) => Kind::Scorer,
            Self::Provider(_) => Kind::Provider,
            Self::Recipe(_) => Kind::Recipe,
            Self::BinaryExtractor(_) => Kind::BinaryExtractor,
        }
    }
}

/// A hook in the `initialize` reply (`HookDecl`).
#[derive(Debug, Clone, Serialize)]
pub(crate) struct HookDecl {
    pub(crate) kind: &'static str,
    pub(crate) id: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) formats: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) tags: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) suffixes: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) harnesses: Vec<String>,
}

/// A registered hook: its declaration and its handler.
pub(crate) struct Hook {
    pub(crate) decl: HookDecl,
    pub(crate) handler: Handler,
}

/// What the session negotiated, as the workers read it.
#[derive(Debug)]
pub(crate) struct Session {
    pub(crate) offline: bool,
    pub(crate) features: Arc<[String]>,
    pub(crate) max_batch: usize,
    pub(crate) max_body: usize,
}

/// What a hook request comes to.
pub(crate) enum Outcome {
    /// The body of the success response.
    Body(Vec<u8>),
    /// A request-level error.
    Error(ErrorObject),
    /// The handler stopped after a cancel.
    Cancelled,
}

/// Run one hook request with the params the host sent.
pub(crate) fn run(
    hooks: &[Hook],
    kind: Kind,
    id: u64,
    params: &Value,
    s: &Session,
    ctx: &Context,
) -> Outcome {
    let Some(hook_id) = params
        .as_object()
        .and_then(|p| p.get(kind.params_key()))
        .and_then(Value::as_str)
    else {
        return Outcome::Error(ErrorObject::invalid_params(BAD_PARAMS));
    };
    let Some(hook) = hooks
        .iter()
        .find(|h| h.handler.kind() == kind && h.decl.id == hook_id)
    else {
        return Outcome::Error(ErrorObject::invalid_params(super::wire::UNKNOWN_HOOK));
    };
    let max = s.max_body;
    match &hook.handler {
        Handler::Tagger(h) => fit(
            id,
            per_document(params, s, ctx, false, |d, _| {
                h.tag(d, ctx).map(|t| check_tags(d, t))
            }),
            max,
        ),
        Handler::Extractor(h) => fit(
            id,
            per_document(params, s, ctx, false, |d, _| {
                h.extract(d, ctx).map(|t| check_segments(d, t))
            }),
            max,
        ),
        Handler::Fixer(h) => fit(
            id,
            per_document(params, s, ctx, true, |d, f| {
                h.fix(d, f, ctx).map(|t| check_edits(d, f, t))
            }),
            max,
        ),
        Handler::Scorer(h) => fit(
            id,
            per_document(params, s, ctx, true, |d, f| {
                h.score(d, f, ctx).map(check_score)
            }),
            max,
        ),
        Handler::Reporter(h) => fit(id, reporter(h.as_ref(), params, ctx), max),
        Handler::Provider(h) => fit(id, provider(h.as_ref(), params, s, ctx), max),
        Handler::Recipe(h) => fit(id, recipe(h.as_ref(), params, ctx), max),
        Handler::BinaryExtractor(h) => binary(h.as_ref(), &hook.decl.formats, id, params, s, ctx),
    }
}

/// The success body of `result`, or `message-too-large` when it does not fit.
fn fit<T: Serialize>(id: u64, result: Result<T, Outcome>, max_body: usize) -> Outcome {
    let result = match result {
        Ok(result) => result,
        Err(outcome) => return outcome,
    };
    match success_body(id, &result) {
        Ok(body) if body.len() <= max_body => Outcome::Body(body),
        Ok(_) => Outcome::Error(ErrorObject::too_large()),
        Err(_) => output_invalid(OutputRule::Other),
    }
}

/// Whether the reader of a `kind` request reads a place in `overflow`, the numbers under
/// `params` that no finite `f64` holds. Such a request is invalid; a number in a field that
/// no reader reads, such as an unknown or `x-` key, is ignored (sections 2.2 and 9).
pub(crate) fn reads_overflow(kind: Kind, params: &Value, overflow: &Overflow) -> bool {
    if overflow.is_empty() {
        return false;
    }
    // The handler gets these whole, so it may read any place in them.
    let whole: &[&str] = match kind {
        Kind::Reporter => &["/report", "/options"],
        Kind::Recipe => &["/options"],
        _ => &[],
    };
    whole.iter().any(|at| !overflow.under(at).is_empty())
        || overflow
            .first_read_by(params, |v| read_params(kind, v))
            .is_some()
}

/// The params decoding of [`run`] for `kind`, without the handler call.
fn read_params(kind: Kind, params: &Value) -> Result<(), ()> {
    params
        .get(kind.params_key())
        .and_then(Value::as_str)
        .ok_or(())?;
    let ok = match kind {
        Kind::Tagger | Kind::Extractor | Kind::Fixer | Kind::Scorer => {
            from_value::<DocumentParams>(params).is_ok()
        }
        Kind::Reporter => {
            params
                .get("report")
                .filter(|r| r.is_object())
                .is_some_and(|r| from_value::<ReportVersion>(r).is_ok())
                && options(params).is_some()
        }
        Kind::Provider => from_value::<ProviderParams>(params).is_ok(),
        Kind::Recipe => {
            params.get("harness").and_then(Value::as_str).is_some() && options(params).is_some()
        }
        Kind::BinaryExtractor => from_value::<BinaryParams>(params).is_ok(),
    };
    if ok { Ok(()) } else { Err(()) }
}

fn bad_params() -> Outcome {
    Outcome::Error(ErrorObject::invalid_params(BAD_PARAMS))
}

/// The answer to output that breaks `rule`, which [`report`] logs.
fn output_invalid(rule: OutputRule) -> Outcome {
    Outcome::Error(invalid_error(rule))
}

/// The error object of output that breaks `rule`, which [`report`] logs.
fn invalid_error(rule: OutputRule) -> ErrorObject {
    report(rule);
    ErrorObject::internal(OUTPUT_INVALID)
}

/// Write the line that names the broken rule to standard error, once per invalid output. The
/// line carries the rule's registry id only, never document data (policies section 1.7).
fn report(rule: OutputRule) {
    // Standard error is the plugin's log; losing a line must not fail the request.
    let _ = write_report(&mut std::io::stderr().lock(), rule);
}

/// Write the standard-error line of `rule` to `out`: its registry id only.
fn write_report(out: &mut impl std::io::Write, rule: OutputRule) -> std::io::Result<()> {
    // A machine-readable code line, not a message: the code names the registry entry.
    // ast-grep-ignore: user-text-literal
    let line = format!("slopvac-plugin: output-invalid[{}]\n", rule.code());
    out.write_all(line.as_bytes())
}

/// Output that breaks a rule of the contract.
struct Invalid(OutputRule);

impl From<ReplyError> for Invalid {
    fn from(e: ReplyError) -> Self {
        Self(e.rule())
    }
}

#[derive(Deserialize)]
struct WireDocument {
    id: String,
    text: String,
    #[serde(default)]
    media_type: Option<String>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    findings: Option<Vec<WireFinding>>,
}

#[derive(Deserialize)]
struct WireFinding {
    rule: String,
    severity: String,
    span: Span,
    message: String,
}

#[derive(Deserialize)]
struct DocumentParams {
    documents: Vec<WireDocument>,
}

/// Decode the `documents` of a request: 1 to `maxBatchDocuments` of them, unique ids, and for
/// a fixer or scorer the findings, each inside its document.
fn documents(params: &Value, s: &Session, findings: bool) -> Option<Vec<(Document, Vec<Finding>)>> {
    let p: DocumentParams = from_value(params).ok()?;
    if p.documents.is_empty() || p.documents.len() > s.max_batch {
        return None;
    }
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(p.documents.len());
    for d in p.documents {
        if d.id.is_empty() || !seen.insert(d.id.clone()) {
            return None;
        }
        let selected = if findings {
            let list = d.findings?;
            let len = d.text.len() as u64;
            if list
                .iter()
                .any(|f| f.span.start > f.span.end || f.span.end > len)
            {
                return None;
            }
            list.into_iter()
                .map(|f| Finding::new(f.rule, f.severity, f.span, f.message))
                .collect()
        } else {
            Vec::new()
        };
        let mut doc = Document::new(d.id, d.text);
        doc.media_type = d.media_type;
        doc.path = d.path;
        out.push((doc, selected));
    }
    Some(out)
}

/// Run a document hook over the batch. `produce` returns the entry members, or `Err(Invalid)`
/// for output that breaks a rule; that fails only its document (section 5.3).
fn per_document<T: Serialize>(
    params: &Value,
    s: &Session,
    ctx: &Context,
    findings: bool,
    produce: impl Fn(&Document, &[Finding]) -> Result<Result<T, Invalid>, HookError>,
) -> Result<Results<Entry<DocKey, T>>, Outcome> {
    let docs = documents(params, s, findings).ok_or_else(bad_params)?;
    let mut results = Vec::with_capacity(docs.len());
    for (doc, selected) in docs {
        if ctx.is_cancelled() {
            return Err(Outcome::Cancelled);
        }
        let body = match produce(&doc, &selected) {
            Ok(Ok(members)) => EntryBody::Ok(members),
            Ok(Err(Invalid(rule))) => EntryBody::Err {
                error: invalid_error(rule),
            },
            Err(e) => EntryBody::Err {
                error: ErrorObject::of_hook(&e).ok_or(Outcome::Cancelled)?,
            },
        };
        results.push(Entry {
            key: DocKey { document: doc.id },
            body,
        });
    }
    Ok(Results { results })
}

#[derive(Serialize)]
struct Tags {
    tags: Vec<Tag>,
}

fn check_tags(doc: &Document, tags: Vec<Tag>) -> Result<Tags, Invalid> {
    // The SDK names the span before the kind, where the host checks the kind first, so a tag
    // that breaks both keeps the code the SDK always logged.
    for t in &tags {
        if !t.span.fits(&doc.text) {
            return Err(Invalid(OutputRule::TagSpan));
        }
        hooks::check_tag(&doc.text, &t.kind, t.span, t.confidence)?;
    }
    Ok(Tags { tags })
}

#[derive(Serialize)]
struct Segments {
    segments: Vec<super::api::Segment>,
}

fn check_segments(doc: &Document, segments: Vec<super::api::Segment>) -> Result<Segments, Invalid> {
    // Each segment is checked in full before the next, span first, then context, then order;
    // an overlap logs `plugin-output-invalid`, as it always did.
    let mut end = 0;
    for seg in &segments {
        if !seg.span.fits(&doc.text) {
            return Err(Invalid(OutputRule::SegmentSpan));
        }
        hooks::check_segment(&doc.text, seg.span, &seg.context)?;
        if seg.span.start < end {
            return Err(Invalid(OutputRule::Other));
        }
        end = seg.span.end;
    }
    Ok(Segments { segments })
}

#[derive(Serialize)]
struct Edits {
    edits: Vec<Edit>,
}

/// The fixer rules of section 5.2 and the per-document budget of the threat model (TM-14):
/// each edit names a selected finding and lies inside its span, no two edits overlap, and the
/// inserted bytes stay within the lesser of 1 MiB and four times the selected spans plus 4 KiB.
///
/// The SDK reports a fault in its own order: per edit the span, the finding and its range, then
/// the inserted bytes, then overlap. The host checks the finding before the span and overlap
/// before the inserted bytes ([`hooks::check_edits`]), so an output that breaks several rules
/// logs a different code there.
fn check_edits(doc: &Document, findings: &[Finding], edits: Vec<Edit>) -> Result<Edits, Invalid> {
    if edits.len() > MAX_EDITS_PER_DOCUMENT {
        return Err(Invalid(OutputRule::EditsExceed));
    }
    let mut inserted: u64 = 0;
    for e in &edits {
        if !e.span.fits(&doc.text) {
            return Err(Invalid(OutputRule::EditSpan));
        }
        let Some(finding) = findings.get(e.finding) else {
            return Err(Invalid(OutputRule::EditMissingFinding));
        };
        if !finding.span.contains(&e.span) {
            return Err(Invalid(OutputRule::EditOutsideFinding));
        }
        inserted = inserted.saturating_add(e.text.len() as u64);
    }
    let spanned: u64 = findings
        .iter()
        .map(|f| f.span.end.saturating_sub(f.span.start))
        .sum();
    let limit = (MAX_INSERTED_BYTES as u64).min(spanned.saturating_mul(4).saturating_add(4096));
    if inserted > limit {
        return Err(Invalid(OutputRule::InsertedExceed));
    }
    let mut spans: Vec<Span> = edits.iter().map(|e| e.span).collect();
    spans.sort_by_key(|s| (s.start, s.end));
    let mut reach = 0;
    for s in spans {
        if s.start < reach {
            return Err(Invalid(OutputRule::EditsOverlap));
        }
        reach = reach.max(s.end);
    }
    Ok(Edits { edits })
}

#[derive(Serialize)]
struct Score {
    score: f64,
}

fn check_score(score: f64) -> Result<Score, Invalid> {
    hooks::check_score(score)?;
    Ok(Score { score })
}

#[derive(Deserialize)]
struct ReportVersion {
    schema_version: u64,
}

fn options(params: &Value) -> Option<Map<String, Value>> {
    match params.get("options") {
        None => Some(Map::new()),
        Some(Value::Object(m)) => Some(m.clone()),
        Some(_) => None,
    }
}

fn request_error(e: &HookError) -> Outcome {
    ErrorObject::of_hook(e).map_or(Outcome::Cancelled, Outcome::Error)
}

fn reporter(
    h: &dyn Reporter,
    params: &Value,
    ctx: &Context,
) -> Result<super::api::Rendered, Outcome> {
    let report = params
        .get("report")
        .filter(|r| r.is_object())
        .ok_or_else(bad_params)?;
    let version: ReportVersion = from_value(report).map_err(|_| bad_params())?;
    if version.schema_version != 3 {
        return Err(bad_params());
    }
    let options = options(params).ok_or_else(bad_params)?;
    h.render(report, &options, ctx)
        .map_err(|e| request_error(&e))
}

#[derive(Deserialize)]
struct WireItem {
    id: String,
    text: String,
    #[serde(default)]
    instruction: Option<String>,
}

#[derive(Deserialize)]
struct ProviderParams {
    task: Task,
    model: String,
    items: Vec<WireItem>,
}

#[derive(Serialize)]
struct Completed {
    text: String,
    model: String,
}

fn provider(
    h: &dyn Provider,
    params: &Value,
    s: &Session,
    ctx: &Context,
) -> Result<Results<Entry<ItemKey, Completed>>, Outcome> {
    let p: ProviderParams = from_value(params).map_err(|_| bad_params())?;
    let mut seen = HashSet::new();
    if p.model.is_empty()
        || p.items.is_empty()
        || p.items
            .iter()
            .any(|i| i.id.is_empty() || !seen.insert(i.id.as_str()))
    {
        return Err(bad_params());
    }
    // P16: the refusal comes before the handler, which may open a connection.
    if s.offline {
        return Err(Outcome::Error(ErrorObject::offline()));
    }
    let mut results = Vec::with_capacity(p.items.len());
    for w in p.items {
        if ctx.is_cancelled() {
            return Err(Outcome::Cancelled);
        }
        let mut item = Item::new(w.id, w.text);
        item.instruction = w.instruction;
        let body = match h.complete(&item, p.task, &p.model, ctx) {
            Ok(c) => match check_model(&c.model) {
                Ok(()) => EntryBody::Ok(Completed {
                    text: c.text,
                    model: c.model,
                }),
                Err(Invalid(rule)) => return Err(output_invalid(rule)),
            },
            Err(e) => EntryBody::Err {
                error: ErrorObject::of_hook(&e).ok_or(Outcome::Cancelled)?,
            },
        };
        results.push(Entry {
            key: ItemKey { item: item.id },
            body,
        });
    }
    Ok(Results { results })
}

/// The model a provider names in its reply. An empty one logs `plugin-output-invalid`, as it
/// always did, where the host's own check ([`hooks::check_model`]) names the entry.
fn check_model(model: &str) -> Result<(), Invalid> {
    if model.is_empty() {
        return Err(Invalid(OutputRule::Other));
    }
    hooks::check_model(model)?;
    Ok(())
}

#[derive(Serialize)]
struct Files {
    files: Vec<RecipeFile>,
}

fn recipe(h: &dyn Recipe, params: &Value, ctx: &Context) -> Result<Files, Outcome> {
    let harness = params
        .get("harness")
        .and_then(Value::as_str)
        .filter(|h| !h.is_empty())
        .ok_or_else(bad_params)?;
    let options = options(params).ok_or_else(bad_params)?;
    let files = h
        .plan(harness, &options, ctx)
        .map_err(|e| request_error(&e))?;
    let mut paths = crate::hooks::RecipePaths::new();
    for f in &files {
        if !relative_path(&f.path) {
            return Err(output_invalid(OutputRule::RecipePath));
        }
        let action = match f.action {
            RecipeAction::Write => hooks::RecipeAction::Write,
            RecipeAction::Merge => hooks::RecipeAction::Merge,
            RecipeAction::Remove => hooks::RecipeAction::Remove,
        };
        if let Err(e) = paths.check(&f.path, action, f.content.is_some()) {
            return Err(output_invalid(e.rule()));
        }
    }
    Ok(Files { files })
}

/// The `RecipeFile.path` pattern of the schema, on top of the host's rules
/// ([`hooks::RecipePaths`]): no line terminator. The pattern is ECMAScript, where `.` matches
/// none of the four line terminators, so a path with one does not match.
fn relative_path(path: &str) -> bool {
    !path.contains(['\n', '\r', '\u{2028}', '\u{2029}'])
}

#[derive(Deserialize)]
struct WireBinary {
    id: String,
    format: String,
    byte_length: u64,
    bytes: String,
    #[serde(default)]
    media_type: Option<String>,
    #[serde(default)]
    path: Option<String>,
}

#[derive(Deserialize)]
struct BinaryParams {
    documents: Vec<WireBinary>,
}

#[derive(Serialize)]
struct BinaryMembers {
    outcome: &'static str,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    segments: Vec<BinarySegment>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    unsupported: Vec<BinaryUnsupported>,
}

type BinaryEntry = Entry<DocKey, BinaryMembers>;

#[derive(Serialize)]
struct BorrowedResults<'a> {
    results: &'a [BinaryEntry],
}

fn binary(
    h: &dyn BinaryExtractor,
    formats: &[String],
    id: u64,
    params: &Value,
    s: &Session,
    ctx: &Context,
) -> Outcome {
    let Ok(p) = from_value::<BinaryParams>(params) else {
        return bad_params();
    };
    if p.documents.is_empty() || p.documents.len() > s.max_batch {
        return bad_params();
    }
    // Section 5.5.2: a document whose bytes do not decode to `byte_length` fails the request.
    let mut seen = HashSet::new();
    let mut docs = Vec::with_capacity(p.documents.len());
    for w in p.documents {
        let Some(bytes) = base64::decode(&w.bytes) else {
            return bad_params();
        };
        if w.id.is_empty() || !seen.insert(w.id.clone()) || bytes.len() as u64 != w.byte_length {
            return bad_params();
        }
        let mut doc = BinaryDocument::new(w.id, w.format, bytes);
        doc.media_type = w.media_type;
        doc.path = w.path;
        docs.push(doc);
    }
    let mut results: Vec<BinaryEntry> = Vec::with_capacity(docs.len());
    for doc in docs {
        if ctx.is_cancelled() {
            return Outcome::Cancelled;
        }
        // Section 5.5.1: a format id the hook does not know declines that document only.
        let body = if formats.contains(&doc.format) {
            match h.extract(&doc, ctx) {
                Ok(outcome) => {
                    check_binary(&doc, outcome).unwrap_or_else(|Invalid(rule)| EntryBody::Err {
                        error: invalid_error(rule),
                    })
                }
                Err(e) => match ErrorObject::of_binary(&e) {
                    Some(error) => EntryBody::Err { error },
                    None => return Outcome::Cancelled,
                },
            }
        } else {
            EntryBody::Err {
                error: ErrorObject::unknown_format(),
            }
        };
        results.push(Entry {
            key: DocKey { document: doc.id },
            body,
        });
    }
    fit_binary(id, results, s.max_body)
}

/// Section 5.5.6: a reply that does not fit answers its largest extracted documents with
/// `message-too-large`, one at a time, until it fits. Every segment it sends is complete.
fn fit_binary(id: u64, mut results: Vec<BinaryEntry>, max_body: usize) -> Outcome {
    loop {
        let Ok(body) = success_body(id, &BorrowedResults { results: &results }) else {
            return output_invalid(OutputRule::Other);
        };
        if body.len() <= max_body {
            return Outcome::Body(body);
        }
        let largest = results
            .iter()
            .enumerate()
            .filter(|(_, e)| matches!(e.body, EntryBody::Ok(_)))
            .max_by_key(|(_, e)| serde_json::to_vec(e).map_or(0, |b| b.len()))
            .map(|(i, _)| i);
        let Some(entry) = largest.and_then(|i| results.get_mut(i)) else {
            return Outcome::Error(ErrorObject::too_large());
        };
        entry.body = EntryBody::Err {
            error: ErrorObject::too_large(),
        };
    }
}

impl SegmentFields for BinarySegment {
    fn part(&self) -> &str {
        &self.part
    }
    fn locator(&self) -> &str {
        &self.locator
    }
    fn span(&self) -> Span {
        self.span
    }
    fn text(&self) -> &str {
        &self.text
    }
    fn context(&self) -> &str {
        &self.context
    }
    fn role(&self) -> &str {
        &self.role
    }
    fn kind(&self) -> Option<&str> {
        self.kind.map(|k| match k {
            SegmentKind::Resource => "resource",
            SegmentKind::Element => "element",
        })
    }
}

impl UnsupportedFields for BinaryUnsupported {
    fn part(&self) -> &str {
        &self.part
    }
    fn locator(&self) -> Option<&str> {
        self.locator.as_deref()
    }
    fn media_type(&self) -> Option<&str> {
        self.media_type.as_deref()
    }
}

/// The wire budget of a breach the core names. The core names only the four output budgets.
fn wire_budget(budget: &BudgetName) -> Option<BinaryBudget> {
    match budget {
        BudgetName::Segments => Some(BinaryBudget::Segments),
        BudgetName::Part => Some(BinaryBudget::Part),
        BudgetName::Locator => Some(BinaryBudget::Locator),
        BudgetName::Text => Some(BinaryBudget::Text),
        _ => None,
    }
}

/// Check a binary outcome with the host's rules ([`check_extraction`]). A budget breach
/// fails the document with `extract-budget`; any other broken rule fails the document with
/// `internal-error`.
fn check_binary(
    doc: &BinaryDocument,
    outcome: BinaryOutcome,
) -> Result<EntryBody<BinaryMembers>, Invalid> {
    let (read, segments, unsupported) = match outcome {
        BinaryOutcome::Extracted {
            segments,
            unsupported,
        } => (ReadOutcome::Extracted, segments, unsupported),
        BinaryOutcome::Empty { unsupported } => (ReadOutcome::Empty, Vec::new(), unsupported),
        BinaryOutcome::NoSource => (ReadOutcome::NoSource, Vec::new(), Vec::new()),
    };
    let len = u64::try_from(doc.bytes.len()).unwrap_or(u64::MAX);
    match check_extraction(len, read, &segments, &unsupported) {
        Ok(()) => Ok(EntryBody::Ok(BinaryMembers {
            outcome: read.as_str(),
            segments,
            unsupported,
        })),
        Err(ExtractionError::Budget { budget, limit }) => match wire_budget(&budget) {
            Some(budget) => Ok(EntryBody::Err {
                error: ErrorObject::budget(budget, limit),
            }),
            None => Err(Invalid(OutputRule::Other)),
        },
        Err(ExtractionError::Invalid(_)) => Err(Invalid(OutputRule::Other)),
    }
}

/// The internal error a panicking or unspawnable handler gets.
pub(crate) fn hook_failed() -> ErrorObject {
    ErrorObject::internal(HOOK_FAILED)
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{
        BinaryDocument, BinaryOutcome, BinarySegment, BinaryUnsupported, Span, check_binary,
    };

    /// The entry a document with `segments` and `unsupported` gets: its members, or
    /// `{"budget", "limit"}` of an `extract-budget` error.
    fn checked(segments: Vec<BinarySegment>, unsupported: Vec<BinaryUnsupported>) -> Value {
        let doc = BinaryDocument::new("d", "docx", Vec::new());
        let outcome = BinaryOutcome::Extracted {
            segments,
            unsupported,
        };
        let Ok(body) = check_binary(&doc, outcome) else {
            panic!("the output breaks a rule other than a budget");
        };
        let entry = serde_json::to_value(body).unwrap();
        match entry.get("error") {
            Some(e) => json!({"budget": e["data"]["budget"], "limit": e["data"]["limit"]}),
            None => entry,
        }
    }

    fn segment(locator: &str) -> BinarySegment {
        BinarySegment::new("p", locator, Span::new(0, 0), "t", "prose", "body")
    }

    /// As in the host's validator, a budget breach comes before the outcome's shape: an
    /// `extracted` outcome without segments is invalid only within the budgets.
    #[test]
    fn a_budget_breach_comes_before_the_shape_check() {
        let unsupported = BinaryUnsupported::new("u").with_locator("%".repeat(1025));
        let doc = BinaryDocument::new("d", "docx", Vec::new());
        let outcome = BinaryOutcome::Extracted {
            segments: Vec::new(),
            unsupported: vec![unsupported],
        };
        let body = check_binary(&doc, outcome).ok().unwrap();
        let error = &serde_json::to_value(body).unwrap()["error"];
        assert_eq!(error["data"]["budget"], "locator");
    }

    /// A locator holds at most 3072 code points once escaped: `%` escapes to 3, and U+2028
    /// to 9.
    #[rstest::rstest]
    #[case("%".repeat(1024), None)]
    #[case(
        format!("{}\u{2028}a", "%".repeat(1021)),
        Some(json!({"budget": "locator", "limit": 3072}))
    )]
    fn a_locator_is_capped_once_escaped(#[case] locator: String, #[case] breach: Option<Value>) {
        let with_segment = checked(vec![segment(&locator)], Vec::new());
        let unsupported = BinaryUnsupported::new("u").with_locator(locator);
        let with_unsupported = checked(vec![segment("l")], vec![unsupported]);
        for got in [with_segment, with_unsupported] {
            match &breach {
                Some(breach) => assert_eq!(&got, breach),
                None => assert_eq!(got["outcome"], "extracted"),
            }
        }
    }

    // ---- the rule an output that breaks several rules names
    //
    // The error the plugin returns is one umbrella (`hook produced invalid output`) whatever
    // the rule, and standard error names the rule. The two are pinned apart: the rule and the
    // line it logs, and separately the error object, which must not vary with the rule.

    use super::{
        Document, Edit, Finding, Invalid, OutputRule, Tag, check_edits, check_model, check_score,
        check_segments, check_tags, invalid_error, write_report,
    };
    use crate::driver::api::Segment;
    use crate::driver::wire::{ErrorObject, OUTPUT_INVALID};
    use crate::limits::MAX_EDITS_PER_DOCUMENT;

    const TEXT: &str = "0123456789";

    fn doc() -> Document {
        Document::new("d", TEXT)
    }

    fn rule<T>(got: Result<T, Invalid>) -> OutputRule {
        got.err()
            .map_or_else(|| panic!("the output was accepted"), |Invalid(rule)| rule)
    }

    fn tag(kind: &str, start: u64, end: u64, confidence: f64) -> Tag {
        Tag::new(kind, Span::new(start, end), confidence, "")
    }

    #[rstest::rstest]
    #[case::span_and_kind(tag("Bad Kind", 0, 99, 0.5), OutputRule::TagSpan)]
    #[case::span_and_confidence(tag("ok", 0, 99, 7.0), OutputRule::TagSpan)]
    #[case::kind_and_confidence(tag("Bad Kind", 0, 1, 7.0), OutputRule::TagKind)]
    #[case::all_three(tag("Bad Kind", 5, 1, f64::NAN), OutputRule::TagSpan)]
    #[case::kind(tag("Bad Kind", 0, 1, 0.5), OutputRule::TagKind)]
    #[case::confidence(tag("ok", 0, 1, f64::NAN), OutputRule::TagConfidence)]
    fn a_tag_that_breaks_several_rules_names_the_span_first(
        #[case] bad: Tag,
        #[case] want: OutputRule,
    ) {
        assert_eq!(rule(check_tags(&doc(), vec![bad.clone()])), want);
        // A good tag ahead of it changes nothing.
        assert_eq!(
            rule(check_tags(&doc(), vec![tag("ok", 0, 1, 0.5), bad])),
            want
        );
    }

    fn segment_at(start: u64, end: u64, context: &str) -> Segment {
        Segment::new(Span::new(start, end), context)
    }

    #[rstest::rstest]
    #[case::span_and_context(vec![segment_at(0, 99, "Bad Context")], OutputRule::SegmentSpan)]
    #[case::context(vec![segment_at(0, 1, "Bad Context")], OutputRule::SegmentContext)]
    #[case::overlap(
        vec![segment_at(0, 5, "prose"), segment_at(4, 6, "prose")],
        OutputRule::Other
    )]
    #[case::overlap_is_checked_after_the_context_of_the_same_segment(
        vec![segment_at(0, 5, "prose"), segment_at(4, 6, "Bad Context")],
        OutputRule::SegmentContext
    )]
    #[case::overlap_is_checked_after_the_span_of_the_same_segment(
        vec![segment_at(0, 5, "prose"), segment_at(4, 99, "prose")],
        OutputRule::SegmentSpan
    )]
    #[case::the_first_broken_segment_wins_over_a_later_one(
        vec![segment_at(0, 5, "prose"), segment_at(4, 6, "prose"), segment_at(0, 99, "prose")],
        OutputRule::Other
    )]
    #[case::a_later_segment_that_breaks_two_rules(
        vec![segment_at(0, 5, "prose"), segment_at(5, 99, "Bad Context")],
        OutputRule::SegmentSpan
    )]
    fn a_segment_names_the_first_rule_it_breaks_in_the_sdk_order(
        #[case] segments: Vec<Segment>,
        #[case] want: OutputRule,
    ) {
        assert_eq!(rule(check_segments(&doc(), segments)), want);
    }

    fn edit_at(finding: usize, start: u64, end: u64, text: &str) -> Edit {
        Edit::new(finding, Span::new(start, end), text)
    }

    fn finding_at(start: u64, end: u64) -> Finding {
        Finding::new("r", "warning", Span::new(start, end), "m")
    }

    #[rstest::rstest]
    #[case::span_before_finding(vec![edit_at(9, 0, 99, "")], OutputRule::EditSpan)]
    #[case::missing_finding(vec![edit_at(9, 0, 1, "")], OutputRule::EditMissingFinding)]
    #[case::outside_finding(vec![edit_at(0, 3, 7, "")], OutputRule::EditOutsideFinding)]
    #[case::inserted_before_overlap(
        vec![edit_at(0, 0, 2, &"x".repeat(3000)), edit_at(0, 1, 3, &"x".repeat(3000))],
        OutputRule::InsertedExceed
    )]
    #[case::overlap(
        vec![edit_at(0, 0, 2, "x"), edit_at(0, 1, 3, "x")],
        OutputRule::EditsOverlap
    )]
    #[case::a_later_edit_breaks_two_rules(
        vec![edit_at(0, 0, 1, "x"), edit_at(9, 0, 99, "x")],
        OutputRule::EditSpan
    )]
    fn an_edit_names_the_first_rule_it_breaks_in_the_sdk_order(
        #[case] edits: Vec<Edit>,
        #[case] want: OutputRule,
    ) {
        assert_eq!(rule(check_edits(&doc(), &[finding_at(0, 4)], edits)), want);
    }

    #[test]
    fn too_many_edits_come_before_any_edit_is_read() {
        let edits = (0..=MAX_EDITS_PER_DOCUMENT)
            .map(|_| edit_at(9, 0, 99, ""))
            .collect();
        assert_eq!(
            rule(check_edits(&doc(), &[finding_at(0, 4)], edits)),
            OutputRule::EditsExceed
        );
    }

    #[test]
    fn a_score_and_a_provider_model_keep_their_codes() {
        assert_eq!(rule(check_score(f64::NAN)), OutputRule::ScoreNotNumber);
        assert_eq!(rule(check_score(-1.0)), OutputRule::ScoreNegative);
        // The host's own check names the entry; the SDK logs the umbrella code.
        assert_eq!(rule(check_model("")), OutputRule::Other);
        assert!(check_model("m").is_ok());
    }

    #[rstest::rstest]
    #[case(OutputRule::TagSpan, "plugins-hooks-tag-span")]
    #[case(OutputRule::TagKind, "plugins-hooks-tag-kind")]
    #[case(OutputRule::SegmentSpan, "plugins-hooks-segment-span")]
    #[case(OutputRule::EditSpan, "plugins-hooks-edit-span")]
    #[case(OutputRule::EditsOverlap, "plugins-hooks-edits-overlap")]
    #[case(OutputRule::InsertedExceed, "plugins-hooks-inserted-exceed")]
    #[case(OutputRule::Other, "plugin-output-invalid")]
    fn the_standard_error_line_names_only_the_rule(#[case] r: OutputRule, #[case] code: &str) {
        let mut out = Vec::new();
        write_report(&mut out, r).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            format!("slopvac-plugin: output-invalid[{code}]\n")
        );
    }

    #[test]
    fn the_error_object_is_the_same_whichever_rule_was_broken() {
        let umbrella = serde_json::to_value(ErrorObject::internal(OUTPUT_INVALID)).unwrap();
        for r in OutputRule::ALL.iter().copied() {
            assert_eq!(serde_json::to_value(invalid_error(r)).unwrap(), umbrella);
        }
        assert_eq!(umbrella["message"], OUTPUT_INVALID);
    }

    /// A recipe file names its first broken rule: the path, then the missing content, then a
    /// path an earlier file of the plan folds onto.
    #[test]
    fn a_recipe_file_names_the_first_rule_it_breaks() {
        let mut paths = crate::hooks::RecipePaths::new();
        let write = crate::hooks::RecipeAction::Write;
        paths.check("a.md", write, true).unwrap();
        let mut named = |path: &str, content: bool| {
            let refused = paths.check(path, write, content).unwrap_err();
            Invalid::from(refused).0
        };
        assert_eq!(named("../A.md", true), OutputRule::RecipePath);
        assert_eq!(named("../A.md", false), OutputRule::RecipePath);
        assert_eq!(named("A.md", false), OutputRule::RecipeNoContent);
        assert_eq!(named("A.md", true), OutputRule::RecipePathTwice);
    }

    /// The budgets of a binary reply are read in the host's order: the part before the locator
    /// of one segment, and the segments before the unsupported entries.
    #[test]
    fn a_binary_reply_that_breaks_two_budgets_names_the_first() {
        let long = "x".repeat(1025);
        let part_and_locator = BinarySegment::new(
            long.clone(),
            long.clone(),
            Span::new(0, 0),
            "t",
            "prose",
            "body",
        );
        let got = checked(vec![part_and_locator], Vec::new());
        assert_eq!(got, json!({"budget": "part", "limit": 1024}));
        let unsupported = BinaryUnsupported::new(long.clone());
        let got = checked(vec![segment(&long)], vec![unsupported]);
        assert_eq!(got, json!({"budget": "locator", "limit": 1024}));
    }
}
