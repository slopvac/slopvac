//! The hook kinds: params decoding, handler calls, output checks and result bodies
//! (plugin-protocol.md sections 5.1 to 5.5).
//!
//! A handler never sees a document id: the driver walks the batch, calls the handler once per
//! document or item, and writes the id itself (H10). Output that breaks a rule fails the whole
//! request with `internal-error`, as the 0.2 SDK does, except a binary budget breach, which
//! fails only its document with `extract-budget` (section 5.5.5).

use std::collections::HashSet;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::limits::{MAX_EDITS_PER_DOCUMENT, MAX_INSERTED_BYTES};
use crate::reply::Span;
use crate::typed::from_value;

use super::api::{
    BinaryBudget, BinaryDocument, BinaryExtractor, BinaryOutcome, BinarySegment, BinaryUnsupported,
    Context, Document, Edit, Extractor, Finding, Fixer, HookError, Item, Provider, Recipe,
    RecipeAction, RecipeFile, Reporter, Scorer, Tag, Tagger, Task,
};
use super::base64;
use super::wire::{
    BAD_PARAMS, DocKey, Entry, EntryBody, ErrorObject, HOOK_FAILED, ItemKey, OUTPUT_INVALID,
    Results, success_body,
};

/// The binary format ids of the 3.0 list (section 5.5.1).
pub(crate) const BINARY_FORMATS: &[&str] = &[
    "docx",
    "docm",
    "dotx",
    "dotm",
    "pptx",
    "pptm",
    "ppsx",
    "ppsm",
    "potx",
    "potm",
    "xlsx",
    "xlsm",
    "xltx",
    "xltm",
    "odt",
    "odp",
    "ods",
    "drawio-png",
    "excalidraw-png",
    "plantuml-png",
];

/// Segments one binary document may hold (section 5.5.5).
const MAX_SEGMENTS: usize = 1_000_000;
/// Characters of a part name or a locator (section 5.5.5).
const MAX_NAME_CHARS: usize = 1024;
/// Bytes of extracted text per binary document (section 5.5.5).
const MAX_TEXT_BYTES: usize = 32 * 1024 * 1024;
/// Characters of a role or a `media_type` (section 5.5.3).
const MAX_ROLE_CHARS: usize = 64;

/// The hook kinds of protocol v1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Tagger,
    Extractor,
    Reporter,
    Fixer,
    Scorer,
    Provider,
    Recipe,
    BinaryExtractor,
}

impl Kind {
    pub(crate) const ALL: [Self; 8] = [
        Self::Tagger,
        Self::Extractor,
        Self::Reporter,
        Self::Fixer,
        Self::Scorer,
        Self::Provider,
        Self::Recipe,
        Self::BinaryExtractor,
    ];

    /// The kind name, which is also the params key that names the hook id.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Tagger => "tagger",
            Self::Extractor => "extractor",
            Self::Reporter => "reporter",
            Self::Fixer => "fixer",
            Self::Scorer => "scorer",
            Self::Provider => "provider",
            Self::Recipe => "recipe",
            Self::BinaryExtractor => "binary-extractor",
        }
    }

    /// The params key that names the hook id. A binary extractor uses `extractor`.
    fn key(self) -> &'static str {
        match self {
            Self::BinaryExtractor => "extractor",
            other => other.name(),
        }
    }

    pub(crate) fn method(self) -> &'static str {
        match self {
            Self::Tagger => "tagger/tag",
            Self::Extractor => "extractor/extract",
            Self::Reporter => "reporter/render",
            Self::Fixer => "fixer/fix",
            Self::Scorer => "scorer/score",
            Self::Provider => "provider/complete",
            Self::Recipe => "recipe/plan",
            Self::BinaryExtractor => "binary-extractor/extract",
        }
    }

    pub(crate) fn of_method(method: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.method() == method)
    }
}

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
        .and_then(|p| p.get(kind.key()))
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
        Err(_) => Outcome::Error(ErrorObject::internal(OUTPUT_INVALID)),
    }
}

fn bad_params() -> Outcome {
    Outcome::Error(ErrorObject::invalid_params(BAD_PARAMS))
}

fn output_invalid() -> Outcome {
    Outcome::Error(ErrorObject::internal(OUTPUT_INVALID))
}

/// Output that breaks a rule of the contract.
struct Invalid;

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
/// for output that breaks a rule.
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
            Ok(Err(Invalid)) => return Err(output_invalid()),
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
    let ok = tags.iter().all(|t| {
        t.span.fits(&doc.text)
            && crate::is_kebab(&t.kind)
            && t.confidence.is_finite()
            && (0.0..=1.0).contains(&t.confidence)
    });
    if ok { Ok(Tags { tags }) } else { Err(Invalid) }
}

#[derive(Serialize)]
struct Segments {
    segments: Vec<super::api::Segment>,
}

fn check_segments(doc: &Document, segments: Vec<super::api::Segment>) -> Result<Segments, Invalid> {
    let mut end = 0;
    for seg in &segments {
        if !seg.span.fits(&doc.text) || !crate::is_kebab(&seg.context) || seg.span.start < end {
            return Err(Invalid);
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
fn check_edits(doc: &Document, findings: &[Finding], edits: Vec<Edit>) -> Result<Edits, Invalid> {
    if edits.len() > MAX_EDITS_PER_DOCUMENT {
        return Err(Invalid);
    }
    let mut inserted: u64 = 0;
    for e in &edits {
        let inside = findings
            .get(e.finding)
            .is_some_and(|f| f.span.contains(&e.span));
        if !e.span.fits(&doc.text) || !inside {
            return Err(Invalid);
        }
        inserted = inserted.saturating_add(e.text.len() as u64);
    }
    let spanned: u64 = findings.iter().map(|f| f.span.end - f.span.start).sum();
    let limit = (MAX_INSERTED_BYTES as u64).min(spanned.saturating_mul(4).saturating_add(4096));
    if inserted > limit {
        return Err(Invalid);
    }
    let mut spans: Vec<Span> = edits.iter().map(|e| e.span).collect();
    spans.sort_by_key(|s| (s.start, s.end));
    let mut reach = 0;
    for s in spans {
        if s.start < reach {
            return Err(Invalid);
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
    if score.is_finite() && score >= 0.0 {
        Ok(Score { score })
    } else {
        Err(Invalid)
    }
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
            Ok(c) if !c.model.is_empty() => EntryBody::Ok(Completed {
                text: c.text,
                model: c.model,
            }),
            Ok(_) => return Err(output_invalid()),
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
    let ok = files.iter().all(|f| {
        relative_path(&f.path) && (f.action == RecipeAction::Remove || f.content.is_some())
    });
    if ok {
        Ok(Files { files })
    } else {
        Err(output_invalid())
    }
}

/// The `RecipeFile.path` pattern: not empty, not absolute, no drive, no backslash and no `..`
/// segment. The host's check of section 8.2 is the boundary; this keeps a plugin from sending
/// what the schema refuses.
fn relative_path(path: &str) -> bool {
    let drive = matches!(path.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic());
    !path.is_empty()
        && !path.starts_with('/')
        && !drive
        && !path.contains('\\')
        && !path.split('/').any(|s| s == "..")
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
                Ok(outcome) => match check_binary(&doc, outcome) {
                    Ok(members) => members,
                    Err(Invalid) => return output_invalid(),
                },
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
            return output_invalid();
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

/// A part, locator or unsupported name: 1 to 1024 characters with no control or
/// bidirectional control character. `Err(Some(_))` is the `part` or `locator` budget.
fn name_ok(name: &str) -> bool {
    !name.is_empty()
        && !name.chars().any(|c| {
            matches!(c, '\u{0}'..='\u{1f}' | '\u{7f}'..='\u{9f}' | '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

fn over_budget(name: &str) -> bool {
    name.chars().nth(MAX_NAME_CHARS).is_some()
}

/// Check a binary outcome. Budgets come first, and a breach fails the document with
/// `extract-budget`; any other broken rule fails the request.
fn check_binary(
    doc: &BinaryDocument,
    outcome: BinaryOutcome,
) -> Result<EntryBody<BinaryMembers>, Invalid> {
    let (name, segments, unsupported) = match outcome {
        BinaryOutcome::Extracted {
            segments,
            unsupported,
        } if !segments.is_empty() => ("extracted", segments, unsupported),
        BinaryOutcome::Extracted { .. } => return Err(Invalid),
        BinaryOutcome::Empty { unsupported } => ("empty", Vec::new(), unsupported),
        BinaryOutcome::NoSource => ("no-source", Vec::new(), Vec::new()),
    };
    let budget = |budget, limit: usize| {
        Ok(EntryBody::Err {
            error: ErrorObject::budget(budget, limit as u64),
        })
    };
    if segments.len() > MAX_SEGMENTS {
        return budget(BinaryBudget::Segments, MAX_SEGMENTS);
    }
    let named = segments.iter().map(|s| (&s.part, Some(&s.locator)));
    let skipped = unsupported.iter().map(|u| (&u.part, u.locator.as_ref()));
    for (part, locator) in named.chain(skipped) {
        if over_budget(part) {
            return budget(BinaryBudget::Part, MAX_NAME_CHARS);
        }
        if locator.is_some_and(|l| over_budget(l)) {
            return budget(BinaryBudget::Locator, MAX_NAME_CHARS);
        }
    }
    let text: usize = segments.iter().map(|s| s.text.len()).sum();
    if text > MAX_TEXT_BYTES {
        return budget(BinaryBudget::Text, MAX_TEXT_BYTES);
    }
    let len = doc.bytes.len() as u64;
    let mut locators = HashSet::new();
    for s in &segments {
        let ok = s.span.start <= s.span.end
            && s.span.end <= len
            && !s.text.is_empty()
            && name_ok(&s.part)
            && name_ok(&s.locator)
            && locators.insert(s.locator.as_str())
            && crate::is_kebab(&s.context)
            && crate::is_kebab(&s.role)
            && s.role.len() <= MAX_ROLE_CHARS;
        if !ok {
            return Err(Invalid);
        }
    }
    for u in &unsupported {
        let media = u
            .media_type
            .as_ref()
            .is_none_or(|m| !m.is_empty() && m.chars().nth(MAX_NAME_CHARS).is_none());
        if !name_ok(&u.part) || !u.locator.as_ref().is_none_or(|l| name_ok(l)) || !media {
            return Err(Invalid);
        }
    }
    Ok(EntryBody::Ok(BinaryMembers {
        outcome: name,
        segments,
        unsupported,
    }))
}

/// The internal error a panicking or unspawnable handler gets.
pub(crate) fn hook_failed() -> ErrorObject {
    ErrorObject::internal(HOOK_FAILED)
}
