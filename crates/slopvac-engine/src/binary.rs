//! Binary hosts: containers such as a `.docx` or a `.drawio.png` whose prose an extractor
//! returns as text segments (plugin-protocol.md section 5.5, positions.md section Binary
//! hosts).
//!
//! [`Engine::lint_binary`] detects the format from the name and the bytes, hands the file to
//! the one extractor that reads the format, passes the reply through the shared validator of
//! `slopvac-extract`, and lints each segment as its own text run. The findings of all
//! segments make one [`slopvac_model::Document`] for the container. Each finding carries the
//! `origin` of its segment and no fix.
//!
//! An extractor implements [`BinaryExtractor`]. The engine ships two: one for the PNG
//! formats whose decoder `slopvac-diagrams` has, and one for every OOXML and `OpenDocument`
//! format that `slopvac-office` reads. [`Engine::with_binary_extractors`] registers others
//! for the remaining formats.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use slopvac_diagrams::{ExtractionStatus, Format as DiagramFormat, Fragment};
use slopvac_extract::{
    BinaryFormat, BudgetName, ByteSpan, Clock, Deadline, DeclineReason, Detection,
    EXTRACT_DEADLINE, Evidence, Extraction, Extractor, Failure, Family, MAX_LOCATOR_CHARS,
    MainContentType, NameClass, Outcome, ReadOutcome, Reply, Segment, Signature, SystemClock,
    ValidSegment, Validated, ValidationError, ZipProbe, classify_name, resolve, validate,
};
use slopvac_model::{
    BomMode, ContextTag, Contexts, Finding, GenreResult, KebabName, NonEmptyString, Notice,
    NoticeData, NoticeLevel, NoticeMessage, SegmentRange, Span,
};

use crate::directives::Lines;
use crate::lint::{ChosenGenre, Counts, Engine, EngineError, Input, Kind, LintOutcome, notice};
use crate::messages::{EngineNotice, EnginePhrase, EngineText};

/// One binary file to lint.
///
/// Build one with [`BinaryInput::new`] and the `with_*` setters. The struct is
/// `#[non_exhaustive]`, so a new field is not a breaking change for callers.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct BinaryInput<'a> {
    /// The path, as shown in the report. Its suffix picks the candidate format unless
    /// [`BinaryInput::name`] is set.
    pub path: &'a str,
    /// The whole file.
    pub bytes: &'a [u8],
    /// The format the host detected already. When unset, the engine detects it from the
    /// name and the bytes by the rules of plugin-protocol.md section 5.5.1.
    pub format: Option<BinaryFormat>,
    /// The name whose suffix picks the candidate format, when it is not the name of
    /// [`BinaryInput::path`]: a symlink the user named is selected and detected by its own
    /// name, while the report shows the file it resolves to.
    pub name: Option<&'a str>,
    /// The path relative to the project root, for matching `[[genres]]` file patterns.
    pub relative_path: Option<&'a str>,
    /// The genre the document declares, as for [`Input::declared_genre`].
    pub declared_genre: Option<&'a str>,
    /// The clock the extraction deadline reads: the system clock unless a test sets one.
    pub clock: &'static dyn Clock,
}

impl<'a> BinaryInput<'a> {
    /// A binary file whose format the engine detects.
    #[must_use]
    pub const fn new(path: &'a str, bytes: &'a [u8]) -> Self {
        Self {
            path,
            bytes,
            format: None,
            name: None,
            relative_path: None,
            declared_genre: None,
            clock: &SystemClock,
        }
    }

    /// The same input detected by the suffix of `name` instead of the suffix of its path.
    #[must_use]
    pub const fn with_name(mut self, name: &'a str) -> Self {
        self.name = Some(name);
        self
    }

    /// The same input with the format the host detected, so the engine does not detect it
    /// again.
    #[must_use]
    pub const fn with_format(mut self, format: BinaryFormat) -> Self {
        self.format = Some(format);
        self
    }

    /// The same input with its path relative to the project root.
    #[must_use]
    pub const fn with_relative_path(mut self, relative_path: &'a str) -> Self {
        self.relative_path = Some(relative_path);
        self
    }

    /// The same input with the genre it declares, already validated against the project's
    /// policy.
    #[must_use]
    pub const fn with_declared_genre(mut self, genre: &'a str) -> Self {
        self.declared_genre = Some(genre);
        self
    }

    /// The same input with the clock that its extraction deadline reads, so a test can pass
    /// the deadline without waiting.
    #[must_use]
    pub const fn with_clock(mut self, clock: &'static dyn Clock) -> Self {
        self.clock = clock;
        self
    }
}

/// A binary file read once: its detected format, the segments its extractor returned,
/// checked by the shared validator, and the container's genre chosen from them. Build one
/// with [`Engine::read_binary`], read its genre with [`Engine::detect_binary_genre`], and
/// lint it with [`Engine::lint_binary_read`], so the extractor reads the file once and the
/// genre is detected once. It is valid only for the input it was read from: the engine
/// refuses it for other bytes, another format or name, or other genre inputs.
#[derive(Debug)]
pub struct BinaryRead {
    /// What the read was made from, so it can be refused for another input.
    origin: Origin,
    /// The read, or the refusal of a format no extractor of the engine reads.
    read: Result<Read, EngineError>,
    /// The container's genre, chosen once from the read.
    genre: ChosenGenre,
}

/// What a [`BinaryRead`] depends on: the bytes, what picks the extractor, and the inputs of
/// genre selection.
#[derive(Debug, PartialEq, Eq)]
struct Origin {
    len: usize,
    digest: u64,
    /// The format the host set.
    format: Option<BinaryFormat>,
    /// The name the format is detected by, when the host set no format.
    name: Option<String>,
    path: String,
    relative_path: Option<String>,
    declared_genre: Option<String>,
}

impl Origin {
    fn of(input: &BinaryInput<'_>) -> Self {
        Self {
            len: input.bytes.len(),
            digest: bytes_digest(input.bytes),
            format: input.format,
            name: input
                .format
                .is_none()
                .then(|| input.name.unwrap_or(input.path).to_owned()),
            path: input.path.to_owned(),
            relative_path: input.relative_path.map(str::to_owned),
            declared_genre: input.declared_genre.map(str::to_owned),
        }
    }
}

/// What reading a binary file gave.
#[derive(Debug)]
enum Read {
    /// Detection or extraction ended the document without segments.
    Ended(Effects),
    /// The extractor's reply, checked by the shared validator.
    Validated(Validated),
}

impl Read {
    /// The text the container's genre is detected over: its segment texts joined in reading
    /// order, or none.
    fn genre_text(&self) -> String {
        match self {
            Self::Validated(validated) if validated.outcome() == ReadOutcome::Extracted => {
                joined(validated.segments())
            }
            _ => String::new(),
        }
    }
}

impl BinaryRead {
    /// Whether the read ended the file without segments, as a failure of its extractor does.
    /// Such a read holds no extracted text.
    #[must_use]
    pub const fn ended(&self) -> bool {
        matches!(self.read, Ok(Read::Ended(_)))
    }

    /// Refuse the read for another input.
    fn check(&self, input: &BinaryInput<'_>) -> Result<(), EngineError> {
        if self.origin == Origin::of(input) {
            Ok(())
        } else {
            Err(EngineError::Internal(
                EnginePhrase::BinaryReadMismatch.text(),
            ))
        }
    }
}

/// A digest of `bytes`, to tell that a read belongs to the bytes it is used with. It is not a
/// security boundary.
fn bytes_digest(bytes: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

/// The texts of `segments` joined in reading order, which the container's genre is detected
/// over.
fn joined(segments: &[ValidSegment]) -> String {
    segments
        .iter()
        .map(ValidSegment::text)
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// An extractor that reads binary files of some formats and returns their prose as
/// segments. It is the native side of the `binary-extractor` contract (plugin-protocol.md
/// section 5.5): the engine checks every reply with the shared validator.
pub trait BinaryExtractor: Send + Sync {
    /// The formats it reads.
    fn formats(&self) -> &[BinaryFormat];

    /// Read one file of `format`. A failure returns no segments.
    fn extract(&self, format: BinaryFormat, bytes: &[u8]) -> Reply;

    /// Read one file of `format` like [`BinaryExtractor::extract`], stopping when `deadline`
    /// passes. A first-party extractor runs in the host and cannot be killed, so it checks
    /// the deadline between the parts it reads (plugin-protocol.md section 5.5.5). The
    /// default ignores the deadline.
    fn extract_until(&self, format: BinaryFormat, bytes: &[u8], deadline: Deadline) -> Reply {
        let _ = deadline;
        self.extract(format, bytes)
    }

    /// Who produced the output, which decides the code of a validation failure. A
    /// first-party extractor keeps the default.
    fn source(&self) -> Extractor {
        Extractor::BuiltIn
    }

    /// Read one file of `format` through a host that can fail the request before the
    /// extractor answers, such as the plugin host of a `binary-extractor` hook. The engine
    /// calls this method, never [`BinaryExtractor::extract`] directly. An in-process extractor
    /// keeps the default, which never fails and reads as [`BinaryExtractor::extract_until`].
    ///
    /// # Errors
    /// [`HookFailure`] with the host's code, such as `plugin-timeout`: the document gets one
    /// `unchecked` entry with that code, and the run exits 2.
    fn try_extract(
        &self,
        format: BinaryFormat,
        bytes: &[u8],
        deadline: Deadline,
    ) -> Result<Reply, HookFailure> {
        Ok(self.extract_until(format, bytes, deadline))
    }
}

/// A host failure of one extraction request: no extractor answer reached the engine. The code
/// is a stable code that another catalog registers, such as `message-too-large`,
/// `plugin-timeout`, `plugin-output-invalid` or a transport code of the plugin host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HookFailure {
    code: &'static str,
}

impl HookFailure {
    /// A failure under `code`.
    #[must_use]
    pub const fn new(code: &'static str) -> Self {
        Self { code }
    }

    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        self.code
    }
}

/// The built-in extractor that reads `format`, or `None` when the engine ships none.
///
/// The conformance tests of the plugin host use it to run the first-party extractors through
/// the wire adapter, and a host that embeds the engine can reuse it. It returns the same
/// extractors that [`Engine`] uses for a file of `format`.
#[must_use]
pub fn builtin_binary_extractor(format: BinaryFormat) -> Option<&'static dyn BinaryExtractor> {
    if PNG_READS.contains(&format) {
        Some(&DiagramPng)
    } else if slopvac_office::FORMATS.contains(&format) {
        Some(&Office)
    } else {
        None
    }
}

/// The binary extractors of one engine, at most one per format, and the formats that the
/// host found ambiguous, each with the hooks that claim it.
#[derive(Clone, Default)]
pub(crate) struct Extractors {
    list: Vec<Arc<dyn BinaryExtractor>>,
    ambiguous: HashMap<BinaryFormat, Vec<String>>,
}

impl Extractors {
    /// The extractors the engine ships.
    pub(crate) fn builtin() -> Self {
        Self {
            list: vec![Arc::new(DiagramPng), Arc::new(Office)],
            ambiguous: HashMap::new(),
        }
    }

    /// Add `extractor`, refusing one that reads a format another extractor reads.
    fn add(&mut self, extractor: Arc<dyn BinaryExtractor>) -> Result<(), EngineError> {
        if extractor
            .formats()
            .iter()
            .any(|&format| self.find(format).is_some())
        {
            return Err(EngineError::Internal(
                EnginePhrase::BinaryExtractorTwice.text(),
            ));
        }
        self.list.push(extractor);
        Ok(())
    }

    /// Make `extractor` the only reader of `format`. An extractor that read `format` before
    /// keeps its other formats, and `extractor` reads no format but `format`.
    fn replace(&mut self, format: BinaryFormat, extractor: Arc<dyn BinaryExtractor>) {
        let list = std::mem::take(&mut self.list);
        self.list = list
            .into_iter()
            .filter_map(|old| without(old, format))
            .collect();
        self.list.push(Arc::new(OnlyFormat {
            inner: extractor,
            formats: vec![format],
        }));
    }

    /// The extractor that reads `format`.
    fn find(&self, format: BinaryFormat) -> Option<&dyn BinaryExtractor> {
        self.list
            .iter()
            .find(|e| e.formats().contains(&format))
            .map(AsRef::as_ref)
    }
}

/// `extractor` without `format`, or `None` when `format` was its only one.
fn without(
    extractor: Arc<dyn BinaryExtractor>,
    format: BinaryFormat,
) -> Option<Arc<dyn BinaryExtractor>> {
    if !extractor.formats().contains(&format) {
        return Some(extractor);
    }
    let formats: Vec<BinaryFormat> = extractor
        .formats()
        .iter()
        .copied()
        .filter(|&f| f != format)
        .collect();
    if formats.is_empty() {
        return None;
    }
    Some(Arc::new(OnlyFormat {
        inner: extractor,
        formats,
    }))
}

/// An extractor narrowed to some of its formats.
struct OnlyFormat {
    inner: Arc<dyn BinaryExtractor>,
    formats: Vec<BinaryFormat>,
}

impl BinaryExtractor for OnlyFormat {
    fn formats(&self) -> &[BinaryFormat] {
        &self.formats
    }

    fn extract(&self, format: BinaryFormat, bytes: &[u8]) -> Reply {
        self.inner.extract(format, bytes)
    }

    fn extract_until(&self, format: BinaryFormat, bytes: &[u8], deadline: Deadline) -> Reply {
        self.inner.extract_until(format, bytes, deadline)
    }

    fn source(&self) -> Extractor {
        self.inner.source()
    }

    fn try_extract(
        &self,
        format: BinaryFormat,
        bytes: &[u8],
        deadline: Deadline,
    ) -> Result<Reply, HookFailure> {
        self.inner.try_extract(format, bytes, deadline)
    }
}

/// The built-in extractor for the PNG formats that `slopvac-diagrams` decodes. Each label
/// is one segment: the locator is the fragment's logical name, such as
/// `drawio/Page-1/node[2]`, and the part names the text chunk, such as `tEXt:mxfile`.
/// A locator is unique in the file (plugin-protocol.md section 5.5.3): the first label of a
/// name keeps it, and each later one, in reading order, adds the first free occurrence
/// suffix from `[2]` on, such as `drawio/Page-1/node[2][2]`. The extractor reserves every name
/// first, so a generated suffix never takes the name of a later label.
struct DiagramPng;

/// The PNG formats with a decoder, and their diagram format and chunk keyword.
const PNG_FORMATS: &[(BinaryFormat, DiagramFormat, &str)] = &[
    (BinaryFormat::DrawioPng, DiagramFormat::DrawioPng, "mxfile"),
    (
        BinaryFormat::ExcalidrawPng,
        DiagramFormat::ExcalidrawPng,
        "application/vnd.excalidraw+json",
    ),
    (
        BinaryFormat::PlantumlPng,
        DiagramFormat::PlantUmlPng,
        "plantuml",
    ),
];

/// The formats [`DiagramPng`] reads, in the order of [`PNG_FORMATS`].
const PNG_READS: &[BinaryFormat] = &[
    BinaryFormat::DrawioPng,
    BinaryFormat::ExcalidrawPng,
    BinaryFormat::PlantumlPng,
];

/// The role of a diagram label segment.
const LABEL_ROLE: &str = "label";

impl BinaryExtractor for DiagramPng {
    fn formats(&self) -> &[BinaryFormat] {
        PNG_READS
    }

    fn extract(&self, format: BinaryFormat, bytes: &[u8]) -> Reply {
        let Some(&(_, diagram, keyword)) = PNG_FORMATS.iter().find(|(f, _, _)| *f == format) else {
            return Reply::Failed(Failure::Declined(DeclineReason::UnknownFormat));
        };
        let extraction = slopvac_diagrams::extract_bytes(diagram, bytes, 0);
        match extraction.status {
            ExtractionStatus::Ok => {
                let mut segments: Vec<Segment> = extraction
                    .fragments
                    .iter()
                    .filter_map(|f| label_segment(bytes, keyword, f))
                    .collect();
                let names: Vec<String> = segments
                    .iter_mut()
                    .map(|s| std::mem::take(&mut s.locator))
                    .collect();
                let locators = match unique_locators(&names, LOCATOR_CHARS) {
                    Ok(locators) => locators,
                    Err(error) => return Reply::Failed(error.failure()),
                };
                for (segment, locator) in segments.iter_mut().zip(locators) {
                    segment.locator = locator;
                }
                let outcome = if segments.is_empty() {
                    ReadOutcome::Empty
                } else {
                    ReadOutcome::Extracted
                };
                Reply::Read(Extraction::new(outcome, segments, Vec::new()))
            }
            ExtractionStatus::NoSource => Reply::Read(Extraction::new(
                ReadOutcome::NoSource,
                Vec::new(),
                Vec::new(),
            )),
            ExtractionStatus::BudgetExhausted(hit) => Reply::Failed(Failure::Budget {
                budget: BudgetName::parse(hit.cap),
                limit: hit.limit,
            }),
            ExtractionStatus::Unsupported(_) => {
                Reply::Failed(Failure::Declined(DeclineReason::VariantUnsupported))
            }
            // A malformed diagram, or a status added later: the file is not read.
            _ => Reply::Failed(Failure::Malformed),
        }
    }
}

/// The segment of one diagram label, or `None` for a label with no text. Its locator is the
/// fragment's logical name, which [`unique_locators`] then makes unique.
fn label_segment(bytes: &[u8], keyword: &str, fragment: &Fragment) -> Option<Segment> {
    let text = match &fragment.text {
        Some(text) => text.clone(),
        None => std::str::from_utf8(bytes.get(fragment.span.clone())?)
            .ok()?
            .to_owned(),
    };
    if text.is_empty() {
        return None;
    }
    // A PNG chunk is its length, its four-byte type, then its data, which the span covers.
    let chunk = fragment
        .span
        .start
        .checked_sub(4)
        .and_then(|start| bytes.get(start..fragment.span.start))
        .filter(|t| t.iter().all(u8::is_ascii_alphabetic))
        .and_then(|t| std::str::from_utf8(t).ok());
    let part = chunk.map_or_else(|| keyword.to_owned(), |t| format!("{t}:{keyword}"));
    let span = ByteSpan::new(
        u64::try_from(fragment.span.start).ok()?,
        u64::try_from(fragment.span.end).ok()?,
    );
    Some(Segment::new(
        part,
        fragment.logical.clone(),
        span,
        text,
        slopvac_diagrams::CONTEXT,
        LABEL_ROLE,
    ))
}

/// The built-in extractor for the OOXML and `OpenDocument` formats that `slopvac-office`
/// reads. A first-party extractor runs in the host through this adapter (plugin-protocol.md
/// section 5.5), so it keeps the default [`Extractor::BuiltIn`] source.
struct Office;

impl BinaryExtractor for Office {
    fn formats(&self) -> &[BinaryFormat] {
        slopvac_office::FORMATS
    }

    fn extract(&self, format: BinaryFormat, bytes: &[u8]) -> Reply {
        slopvac_office::extract(format, bytes)
    }

    fn extract_until(&self, format: BinaryFormat, bytes: &[u8], deadline: Deadline) -> Reply {
        slopvac_office::extract_until(format, bytes, deadline)
    }
}

/// The most characters in a locator (plugin-protocol.md section 5.5.5).
#[expect(
    clippy::cast_possible_truncation,
    reason = "the limit is 1024, which every usize holds"
)]
const LOCATOR_CHARS: usize = MAX_LOCATOR_CHARS as usize;

/// The locators of the labels named `names`, in reading order, each unique among them.
///
/// The function reserves every name first, so the first label of each name keeps it, and a
/// generated suffix never takes a name that a later label holds. Each later label of a name
/// then takes, in reading order, the first free suffix `[n]` from `[2]` on. When the name
/// and its suffix pass the locator limit, the function cuts the name at a character
/// boundary to make room. The result is an error when a label finds no room for a suffix
/// within `limit`, or when an ordinal overflows: a diagram under the fragment cap causes
/// neither.
fn unique_locators(names: &[String], limit: usize) -> Result<Vec<String>, LocatorError> {
    let mut locators = Locators {
        taken: names.iter().cloned().collect(),
        next: HashMap::new(),
    };
    let mut firsts: HashSet<&str> = HashSet::new();
    names
        .iter()
        .map(|name| {
            if firsts.insert(name) {
                Ok(name.clone())
            } else {
                locators.repeat(name, limit)
            }
        })
        .collect()
}

/// Why no locator was found for a repeated label name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LocatorError {
    /// The suffix does not fit the locator limit: a limit was exceeded.
    NoRoom,
    /// An ordinal passed `u64`. The fragment cap makes this unreachable, so it means a
    /// broken invariant of this function, not a property of the file.
    OrdinalOverflow,
}

impl LocatorError {
    /// The failure the extractor reports. A suffix past the limit is the `locator` budget
    /// (plugin-protocol.md section 5.5.5), not malformed bytes. An ordinal overflow has no
    /// budget to name, so it is reported as malformed; the error carries no label text.
    fn failure(self) -> Failure {
        match self {
            Self::NoRoom => Failure::Budget {
                budget: BudgetName::Locator,
                limit: MAX_LOCATOR_CHARS,
            },
            Self::OrdinalOverflow => Failure::Malformed,
        }
    }
}

/// The room for the ordinals of `digits` digits, which run from `low`: the first ordinal
/// past them, and the characters left of `limit` for the name once `[` and `]` and the
/// digits take theirs. An error when the first ordinal past them overflows `u64`
/// ([`LocatorError::OrdinalOverflow`]) or the suffix does not fit `limit`
/// ([`LocatorError::NoRoom`]).
fn width(digits: usize, low: u64, limit: usize) -> Result<(u64, usize), LocatorError> {
    let room = digits
        .checked_add(2)
        .and_then(|suffix| limit.checked_sub(suffix))
        .ok_or(LocatorError::NoRoom)?;
    let top = low.checked_mul(10).ok_or(LocatorError::OrdinalOverflow)?;
    Ok((top, room))
}

/// The locators taken in one diagram, and where the search for a free suffix resumes.
struct Locators {
    /// Every name and every locator given so far.
    taken: HashSet<String>,
    /// The next ordinal to try for each cut stem and suffix width in digits. A suffix of
    /// another width can need a shorter stem, so each width keeps its own cursor. The
    /// ordinals below a cursor are all taken, so no try repeats, and the work stays linear
    /// in the number of labels.
    next: HashMap<(String, usize), u64>,
}

impl Locators {
    /// The locator of a later label named `name`: the name with the first free suffix `[n]`
    /// from `[2]` on, cut to fit the locator limit.
    fn repeat(&mut self, name: &str, limit: usize) -> Result<String, LocatorError> {
        // The ordinals of `digits` digits run from `low` (at least 2) to `10 * low - 1`.
        // The search ends, because there are fewer labels than ordinals: a diagram keeps at
        // most `MAX_FRAGMENTS` (100,000) fragments, so no label needs an ordinal past six
        // digits. The arithmetic is exact. A width that overflows `u64`, or that leaves no
        // room in `limit`, cannot occur under that cap, and is refused with an error: a
        // wrapped or clamped suffix could repeat a locator already taken. (The merge base
        // never returned a taken locator, because it returned only after `insert` succeeded;
        // its failure modes were an over-limit locator and an invalid ordinal progression.)
        let mut digits: usize = 1;
        let mut low: u64 = 1;
        loop {
            let (top, room) = width(digits, low, limit)?;
            let high = top - 1;
            let stem = cut(name, room);
            let next = self
                .next
                .entry((stem.to_owned(), digits))
                .or_insert(low.max(2));
            while *next <= high {
                work::tried();
                let locator = format!("{stem}[{next}]");
                *next += 1;
                if self.taken.insert(locator.clone()) {
                    return Ok(locator);
                }
            }
            digits += 1;
            low = top;
        }
    }
}

/// The first `chars` characters of `name`.
fn cut(name: &str, chars: usize) -> &str {
    name.char_indices()
        .nth(chars)
        .map_or(name, |(end, _)| name.split_at(end).0)
}

/// What detection decided before any extractor runs.
enum Detected {
    /// The resolution of the name and the evidence.
    Resolved(Detection),
    /// A plain `.png` whose chunk stream failed the check.
    PngFailed(ExtractionStatus),
    /// A ZIP package that the hardened reader refused: a broken directory, a duplicate or
    /// overlapping entry, or a spent budget.
    ZipFailed(Failure),
}

/// Detect the format of `bytes` named `path` (plugin-protocol.md section 5.5.1). It reads
/// only the signature, the two markers of a ZIP package and the text-chunk keywords of a
/// plain `.png`. The ZIP markers are read under `deadline`, the one deadline of the whole
/// document, so detection and extraction share its time.
fn detect(path: &str, bytes: &[u8], deadline: Deadline) -> Detected {
    let class = classify_name(path);
    if class == NameClass::Other {
        return Detected::Resolved(Detection::NotBinary);
    }
    let evidence = match Signature::sniff(bytes) {
        Signature::Png if class == NameClass::Png => {
            // The suffix matched no longer row, so the first known keyword decides.
            return match slopvac_diagrams::sniff_png(bytes) {
                Ok(Some(diagram)) => Detected::Resolved(
                    PNG_FORMAT_OF
                        .iter()
                        .find(|(d, _)| *d == diagram)
                        .map_or(Detection::NoSource, |&(_, f)| Detection::Format(f)),
                ),
                Ok(None) => Detected::Resolved(Detection::NoSource),
                Err(status) => Detected::PngFailed(status),
            };
        }
        Signature::Png => Evidence::Png(slopvac_extract::PngProbe::default()),
        Signature::Zip => match zip_probe(bytes, deadline) {
            Ok(probe) => Evidence::Zip(probe),
            // Only a name that says ZIP can call a refused package broken. Under any other
            // name the bytes and the name still disagree across families.
            Err(failure) => {
                return match class {
                    NameClass::Format(format) if format.family() != Family::Png => {
                        Detected::ZipFailed(failure)
                    }
                    _ => Detected::Resolved(Detection::Mismatch),
                };
            }
        },
        Signature::CompoundFile => Evidence::CompoundFile,
        Signature::Pdf => Evidence::Pdf,
        _ => Evidence::Other,
    };
    Detected::Resolved(resolve(path, &evidence))
}

/// The listed format of each PNG source format of `slopvac-diagrams`.
const PNG_FORMAT_OF: &[(DiagramFormat, BinaryFormat)] = &[
    (DiagramFormat::DrawioPng, BinaryFormat::DrawioPng),
    (DiagramFormat::ExcalidrawPng, BinaryFormat::ExcalidrawPng),
    (DiagramFormat::PlantUmlPng, BinaryFormat::PlantumlPng),
];

/// The markers of a ZIP package, read through the hardened reader of `slopvac-office`
/// under its contract limits and `deadline`.
///
/// # Errors
/// The failure the reader's refusal maps to: `extract-malformed` for a package that fails a
/// structural check, `extract-budget` for a spent limit, the passed `deadline` included. An
/// encrypted entry gives an unfinished probe instead: the host did not read
/// `[Content_Types].xml`, which never selects a format.
fn zip_probe(bytes: &[u8], deadline: Deadline) -> Result<ZipProbe, Failure> {
    let limits = slopvac_office::Limits {
        deadline: Some(deadline),
        ..slopvac_office::Limits::default()
    };
    let markers = match slopvac_office::probe_markers(bytes, &limits) {
        Ok(markers) => markers,
        Err(slopvac_office::ReadError::Encrypted) => {
            return Ok(ZipProbe::new().with_content_types(MainContentType::Unread));
        }
        Err(error) => return Err(Failure::from(error)),
    };
    let mut probe = ZipProbe::new();
    if let Some(mimetype) = markers.mimetype() {
        probe = probe.with_mimetype(mimetype);
    }
    if markers.has_content_types() {
        probe = probe.with_content_types(
            markers
                .main_content_type()
                .map_or(MainContentType::NotFound, |found| {
                    MainContentType::Found(found.to_owned())
                }),
        );
    }
    Ok(probe)
}

/// What a binary file adds to the report besides its findings.
#[derive(Debug, Clone, Default)]
struct Effects {
    /// Entries of the document's `unchecked`.
    unchecked: Vec<Notice>,
    /// Root notices.
    notices: Vec<Notice>,
}

impl Effects {
    fn unchecked(notice: Notice) -> Self {
        Self {
            unchecked: vec![notice],
            notices: Vec::new(),
        }
    }

    fn notice(notice: Notice) -> Self {
        Self {
            unchecked: Vec::new(),
            notices: vec![notice],
        }
    }
}

/// A notice whose code another catalog registers, with engine text.
fn coded(level: NoticeLevel, code: &'static str, text: &EngineText) -> Result<Notice, EngineError> {
    Ok(Notice::from_catalog(level, message(code, text)?))
}

/// The notice message of `code` with engine text.
fn message(code: &'static str, text: &EngineText) -> Result<NoticeMessage, EngineError> {
    let code = KebabName::new(code).map_err(|e| EngineError::Internal(e.to_string()))?;
    let text =
        NonEmptyString::new(text.to_string()).map_err(|e| EngineError::Internal(e.to_string()))?;
    Ok(NoticeMessage::new(code, text))
}

/// The `unchecked` entry `extract-budget` for `budget` at `limit`.
fn budget_entry(budget: &str, limit: u64) -> Result<Notice, EngineError> {
    let text = EngineText::BinaryBudget {
        budget: budget.to_owned(),
        limit,
    };
    Ok(Notice::from_catalog_data(
        NoticeLevel::Warning,
        message(crate::extract_code::BUDGET, &text)?,
        NoticeData::extract_budget(budget, limit),
    ))
}

/// The `unchecked` entry `extract-malformed` with `reason`.
fn malformed_entry(reason: String) -> Result<Notice, EngineError> {
    coded(
        NoticeLevel::Warning,
        crate::extract_code::MALFORMED,
        &EngineText::BinaryMalformed { reason },
    )
}

/// The report effect of a detection that sends the file to no extractor.
fn detection_effects(detection: Detection) -> Effects {
    match detection {
        Detection::NoSource => {
            Effects::notice(notice(NoticeLevel::Info, &EngineNotice::BinaryNoSource))
        }
        Detection::Encrypted => {
            Effects::unchecked(notice(NoticeLevel::Warning, &EngineNotice::BinaryEncrypted))
        }
        // A detection added later sends the file nowhere until this match learns it.
        _ => Effects::unchecked(notice(
            NoticeLevel::Warning,
            &EngineNotice::BinaryFormatMismatch,
        )),
    }
}

/// The `unchecked` entry `binary-format-ambiguous` of a file of `format` that `hooks` all
/// claim: it names each hook and the config key that would pick one.
fn ambiguous_entry(format: BinaryFormat, hooks: &[String]) -> Notice {
    let hooks: Vec<String> = hooks.iter().map(|hook| format!("`{hook}`")).collect();
    notice(
        NoticeLevel::Warning,
        &EngineNotice::BinaryFormatAmbiguous {
            hooks: hooks.join(", "),
            key: format!("formats.{}", format.as_str()),
        },
    )
}

/// The report effect of a plain `.png` whose chunk stream failed the check.
fn png_effects(status: ExtractionStatus) -> Result<Effects, EngineError> {
    let entry = match status {
        ExtractionStatus::BudgetExhausted(hit) => budget_entry(hit.cap, hit.limit)?,
        other => malformed_entry(
            other
                .reason()
                .map_or_else(|| EnginePhrase::BinaryNotRead.text(), str::to_owned),
        )?,
    };
    Ok(Effects::unchecked(entry))
}

/// The report effect of a reply the validator refused.
fn invalid_effects(error: &ValidationError) -> Result<Effects, EngineError> {
    let entry = match error {
        ValidationError::Budget { budget, limit } => budget_entry(budget.as_str(), *limit)?,
        other => coded(
            NoticeLevel::Warning,
            other.code(),
            &EngineText::BinaryOutputInvalid {
                reason: other.to_string(),
            },
        )?,
    };
    Ok(Effects::unchecked(entry))
}

/// The report effect of an extractor that failed the document.
fn failure_effects(failure: &Failure) -> Result<Effects, EngineError> {
    let entry = match failure {
        Failure::Declined(reason) => notice(
            NoticeLevel::Warning,
            &EngineNotice::BinaryInputDeclined {
                reason: match reason {
                    DeclineReason::UnknownFormat => EnginePhrase::BinaryDeclinedFormat.text(),
                    _ => EnginePhrase::BinaryDeclinedVariant.text(),
                },
            },
        ),
        Failure::Encrypted => notice(NoticeLevel::Warning, &EngineNotice::BinaryEncrypted),
        Failure::Budget { budget, limit } => budget_entry(budget.as_str(), *limit)?,
        // `Malformed`, or a failure added later: the file is not read.
        _ => malformed_entry(EnginePhrase::BinaryNotRead.text())?,
    };
    Ok(Effects::unchecked(entry))
}

/// The report effect of a no-source outcome, which the name decides.
fn no_source_effects(path: &str) -> Effects {
    if slopvac_extract::name_promises_source(path) {
        Effects::unchecked(notice(NoticeLevel::Warning, &EngineNotice::BinaryNoSource))
    } else {
        Effects::notice(notice(NoticeLevel::Info, &EngineNotice::BinaryNoSource))
    }
}

/// Notices in the order they were first added, each at most once. A hash of each notice
/// indexes the list, so adding a notice compares it only with the few that share its hash.
#[derive(Default)]
struct NoticeSet {
    list: Vec<Notice>,
    by_hash: HashMap<u64, Vec<usize>>,
}

impl NoticeSet {
    /// Add each notice of `from` that the set does not hold yet, in order.
    fn extend(&mut self, from: Vec<Notice>) {
        for n in from {
            let slot = self.by_hash.entry(notice_hash(&n)).or_default();
            let list = &self.list;
            if slot.iter().any(|&i| {
                work::compared();
                list.get(i) == Some(&n)
            }) {
                continue;
            }
            slot.push(self.list.len());
            self.list.push(n);
        }
    }

    fn into_vec(self) -> Vec<Notice> {
        self.list
    }
}

/// A hash of the fields that make two notices equal. A field it leaves out only makes more
/// notices share a hash: equality still decides.
fn notice_hash(n: &Notice) -> u64 {
    let mut h = DefaultHasher::new();
    n.code.as_str().hash(&mut h);
    std::mem::discriminant(&n.level).hash(&mut h);
    n.message.as_str().hash(&mut h);
    n.path.hash(&mut h);
    n.data.hash(&mut h);
    h.finish()
}

/// The byte offset in its segment of a finding with no range: the start of its `line`. It
/// reads the line index of the segment's own lint run.
fn line_offset(lines: &Lines<'_>, line: usize) -> usize {
    work::stepped();
    lines.start_or_end(line)
}

/// The physical byte range of `segment` in the container, as a report span.
fn container_span(segment: &ValidSegment) -> Result<Span, EngineError> {
    let span = segment.span();
    let offset = |at: u64| usize::try_from(at).map_err(|e| EngineError::Internal(e.to_string()));
    Span::new(offset(span.start())?, offset(span.end())?)
        .map_err(|e| EngineError::Internal(e.to_string()))
}

/// The cut of `text` that genre detection reads: at most the size of a text document the
/// engine accepts, ending on a character boundary.
fn detection_text(text: &str) -> &str {
    let cap = usize::try_from(slopvac_fs::MAX_DOCUMENT_BYTES).unwrap_or(usize::MAX);
    if text.len() <= cap {
        return text;
    }
    let mut end = cap;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

impl Engine {
    /// Add binary extractors, one per format. The host resolves a format that several
    /// hooks claim before it builds the engine (plugin-protocol.md section 5.5.1), so no
    /// extractor wins a format by order. The built-in extractors read the PNG diagram
    /// formats and every OOXML and `OpenDocument` format of [`slopvac_office::FORMATS`], so
    /// an extractor for one of them needs [`Engine::with_resolved_binary_extractor`].
    ///
    /// # Errors
    /// [`EngineError::Internal`] when two extractors, the built-in ones included, read the
    /// same format.
    pub fn with_binary_extractors(
        mut self,
        extractors: Vec<Box<dyn BinaryExtractor>>,
    ) -> Result<Self, EngineError> {
        for extractor in extractors {
            self.binary.add(Arc::from(extractor))?;
        }
        Ok(self)
    }

    /// Install the host's resolved choice of extractor for `format`. It takes the place of
    /// the extractor that read the format before, the built-in one included. The host makes
    /// this choice when several hooks claim a format and its config maps the format to one
    /// of them (plugin-protocol.md section 5.5.1, check H43). Without such a call, two
    /// extractors for one format stay an error in [`Engine::with_binary_extractors`].
    ///
    /// The extractor reads `format` only. Any other format in its
    /// [`BinaryExtractor::formats`] is ignored, so a resolved choice never takes over a
    /// format the host did not resolve to it. The extractor that lost the format keeps its
    /// other formats. A second call for the same format replaces the first.
    ///
    /// # Errors
    /// [`EngineError::ResolvedExtractorNotRead`] naming `format` when the extractor's
    /// [`BinaryExtractor::formats`] does not list it: an extractor that does not read the
    /// format is not eligible for it (plugin-protocol.md section 5.5.1). The refusal comes
    /// before any change, so no registry is altered. The method consumes the engine and
    /// returns no engine on error, so the caller builds a new one.
    pub fn with_resolved_binary_extractor(
        mut self,
        format: BinaryFormat,
        extractor: Box<dyn BinaryExtractor>,
    ) -> Result<Self, EngineError> {
        if !extractor.formats().contains(&format) {
            return Err(EngineError::ResolvedExtractorNotRead {
                format: format.as_str(),
            });
        }
        self.binary.replace(format, Arc::from(extractor));
        Ok(self)
    }

    /// Record that the hooks `hooks` all claim `format` and the config maps it to none of
    /// them (plugin-protocol.md section 5.5.1, check H43). Each hook is a label:
    /// `plugin <plugin>:<hook>` for a plugin hook and `core:<hook>` for a built-in extractor. A
    /// file of `format` then goes to no extractor, and its one `unchecked` entry is
    /// `binary-format-ambiguous`, which names each hook and the config key
    /// `formats.<format>`. A second call for the same format replaces the hooks.
    #[must_use]
    pub fn with_ambiguous_binary_format(
        mut self,
        format: BinaryFormat,
        hooks: Vec<String>,
    ) -> Self {
        self.binary.ambiguous.insert(format, hooks);
        self
    }

    /// Lint one binary file and return its document and run-level notices.
    ///
    /// Each segment the extractor returns is linted as its own text run: directives,
    /// exclusions and context tags hold within the segment. The genre is chosen once for
    /// the container, and the findings of all segments make one document, sorted by segment,
    /// then position, then rule id, and scored once. Every finding carries an
    /// `origin` with its match range in the segment text, and no fix. Its line and column
    /// count in the segment text, and its span, when it has one, is the segment's physical
    /// byte range in the container.
    ///
    /// A detection or outcome that ends the document without segments gives a document with
    /// no words and no findings, with its entry in [`slopvac_model::Document::unchecked`] or its `info`
    /// notice among the returned notices (plugin-protocol.md section 5.5.4).
    ///
    /// It extracts and chooses the genre as [`Engine::read_binary`] followed by
    /// [`Engine::lint_binary_read`] does, with one difference: for a format that no extractor
    /// of this engine reads, it returns [`EngineError::Unsupported`] before it chooses a genre,
    /// so an unknown declared genre gives no genre error here. [`Engine::read_binary`] chooses
    /// the genre first and returns the same refusal when that choice fails.
    ///
    /// # Errors
    /// [`EngineError::Unsupported`] for a format that no extractor of this engine reads, a
    /// format slopvac does not read, or a name that gives no binary format, and the errors of
    /// [`Engine::lint`] for a segment.
    pub fn lint_binary(&self, input: &BinaryInput<'_>) -> LintOutcome {
        let read = self.read(input)?;
        let chosen = self.container_genre(input, &read.genre_text())?;
        self.lint_read(input, &read, &chosen)
    }

    /// Detect the format of one binary file, extract its segments once and choose the
    /// container's genre from them, so a host can read that genre with
    /// [`Engine::detect_binary_genre`] before it resolves the settings of that genre, then
    /// lint the same read with [`Engine::lint_binary_read`]. A read holds what the extractors
    /// of this engine gave and the genre this engine chose. Another engine with the same
    /// extractors lints it with that genre, not one it would choose itself. A format that
    /// no extractor of this engine reads still gives a read: the engine chooses its genre as
    /// for a container without segments, and [`Engine::lint_binary_read`] refuses it as
    /// [`Engine::lint_binary`] does.
    ///
    /// # Errors
    /// The errors of genre selection, as for [`Engine::lint`], except that for a format no
    /// extractor of this engine reads, a failed genre selection gives the
    /// [`EngineError::Unsupported`] refusal instead.
    pub fn read_binary(&self, input: &BinaryInput<'_>) -> Result<BinaryRead, EngineError> {
        let read = self.read(input);
        let text = read.as_ref().map_or_default(Read::genre_text);
        let (genre, read) = match (self.container_genre(input, &text), read) {
            (Ok(genre), read) => (genre, read),
            (Err(_), Err(unsupported @ EngineError::Unsupported { .. })) => {
                return Err(unsupported);
            }
            (Err(err), _) => return Err(err),
        };
        Ok(BinaryRead {
            origin: Origin::of(input),
            read,
            genre,
        })
    }

    /// The genre of the container that `read` was read from, as [`Engine::lint_binary`]
    /// chooses it: what it declares, then a `[[genres]]` block, then detection over the
    /// segment texts joined in reading order. The read chose it once; this returns it.
    ///
    /// # Errors
    /// [`EngineError`] when `read` was read from another input.
    pub fn detect_binary_genre(
        &self,
        input: &BinaryInput<'_>,
        read: &BinaryRead,
    ) -> Result<GenreResult, EngineError> {
        read.check(input)?;
        Ok(read.genre.0.clone())
    }

    /// Lint a binary file from its read, as [`Engine::lint_binary`] lints it, without
    /// extracting it again or choosing its genre again.
    ///
    /// # Errors
    /// [`EngineError`] when `read` was read from another input, the
    /// [`EngineError::Unsupported`] refusals of [`Engine::lint_binary`], and the errors of
    /// [`Engine::lint`] for a segment.
    pub fn lint_binary_read(&self, input: &BinaryInput<'_>, read: &BinaryRead) -> LintOutcome {
        read.check(input)?;
        match &read.read {
            Ok(inner) => self.lint_read(input, inner, &read.genre),
            Err(err) => Err(err.clone()),
        }
    }

    /// Detect the format of `input`, then extract and validate its segments.
    fn read(&self, input: &BinaryInput<'_>) -> Result<Read, EngineError> {
        // One deadline for the document: it starts before detection reads the ZIP markers,
        // and extraction gets what remains of it.
        let deadline = Deadline::start(input.clock, EXTRACT_DEADLINE);
        let format = match input.format {
            Some(format) => format,
            None => match detect(input.name.unwrap_or(input.path), input.bytes, deadline) {
                Detected::Resolved(Detection::Format(format)) => format,
                Detected::Resolved(Detection::NotBinary) => {
                    return Err(EngineError::Unsupported { format: None });
                }
                Detected::Resolved(Detection::Unsupported(other)) => {
                    return Err(EngineError::Unsupported {
                        format: Some(other.as_str()),
                    });
                }
                Detected::Resolved(detection) => {
                    return Ok(Read::Ended(detection_effects(detection)));
                }
                Detected::PngFailed(status) => return Ok(Read::Ended(png_effects(status)?)),
                Detected::ZipFailed(failure) => {
                    return Ok(Read::Ended(failure_effects(&failure)?));
                }
            },
        };
        if let Some(hooks) = self.binary.ambiguous.get(&format) {
            return Ok(Read::Ended(Effects::unchecked(ambiguous_entry(
                format, hooks,
            ))));
        }
        let Some(extractor) = self.binary.find(format) else {
            return Err(EngineError::Unsupported {
                format: Some(format.as_str()),
            });
        };
        work::extracted();
        let reply = match extractor.try_extract(format, input.bytes, deadline) {
            Ok(reply) => reply,
            Err(failure) => {
                return Ok(Read::Ended(Effects::unchecked(coded(
                    NoticeLevel::Warning,
                    failure.code(),
                    &EngineText::BinaryHookFailed,
                )?)));
            }
        };
        let byte_length = u64::try_from(input.bytes.len()).unwrap_or(u64::MAX);
        Ok(match validate(byte_length, reply, extractor.source()) {
            Ok(Outcome::Read(validated)) => Read::Validated(validated),
            Ok(Outcome::Failed(failure)) => Read::Ended(failure_effects(&failure)?),
            // An outcome added later is not read until this match learns it.
            Ok(_) => Read::Ended(Effects::unchecked(malformed_entry(
                EnginePhrase::BinaryNotRead.text(),
            )?)),
            Err(error) => Read::Ended(invalid_effects(&error)?),
        })
    }

    /// Lint `input` from what [`Engine::read`] gave for it.
    fn lint_read(&self, input: &BinaryInput<'_>, read: &Read, chosen: &ChosenGenre) -> LintOutcome {
        let validated = match read {
            Read::Ended(effects) => {
                return Ok(self.without_segments(input, chosen, effects.clone(), false));
            }
            Read::Validated(validated) => validated,
        };
        let mut skipped = Vec::new();
        for part in validated.unsupported() {
            let text = EngineText::BinaryPartSkipped {
                part: part.part.clone(),
            };
            let n = Notice::from_catalog_data(
                NoticeLevel::Info,
                message(crate::extract_code::UNSUPPORTED, &text)?,
                NoticeData::extract_unsupported(input.path, part.part.clone()),
            );
            skipped.push(n.with_path(input.path));
        }
        let (document, mut notices) = match validated.outcome() {
            ReadOutcome::Extracted => self.lint_segments(input, chosen, validated.segments())?,
            ReadOutcome::NoSource => self.without_segments(
                input,
                chosen,
                no_source_effects(input.name.unwrap_or(input.path)),
                true,
            ),
            // `Empty`, or an outcome added later with no segments.
            _ => self.without_segments(input, chosen, Effects::default(), true),
        };
        // One notice per skipped entry (plugin-protocol.md section 5.5.4), even when two
        // entries render the same.
        notices.extend(skipped);
        Ok((document, notices))
    }

    /// The genre of the container: what it declares, else detection once over the segment
    /// texts joined in reading order.
    fn container_genre(
        &self,
        input: &BinaryInput<'_>,
        joined: &str,
    ) -> Result<ChosenGenre, EngineError> {
        let mut text = Input::new(input.path, detection_text(joined)).with_bom(BomMode::Buffer);
        text.relative_path = input.relative_path;
        text.declared_genre = input.declared_genre;
        self.choose_genre(&text)
    }

    /// The document of a container that ends without segments: no words, no findings, the
    /// genre `chosen` and the effects of its outcome. When `score` is set, as for a container
    /// read with no text, the scorers read the empty text, so a minimum can fail it; a
    /// container that was not read is not scored.
    fn without_segments(
        &self,
        input: &BinaryInput<'_>,
        chosen: &ChosenGenre,
        effects: Effects,
        score: bool,
    ) -> (slopvac_model::Document, Vec<Notice>) {
        let genre = chosen.0.clone();
        let mut unchecked = effects.unchecked;
        let mut notices = effects.notices;
        let scored = score
            .then(|| self.score_segments(input.path, "", &[]))
            .flatten();
        if let Some(scored) = &scored {
            unchecked.extend(scored.notices.iter().cloned());
        }
        for n in unchecked.iter_mut().chain(notices.iter_mut()) {
            n.path = Some(input.path.to_owned());
        }
        let mut document = self.scored(
            input.path,
            genre,
            Contexts::default(),
            Counts::default(),
            Vec::new(),
            unchecked,
        );
        crate::hooks::apply_scores(&mut document, scored);
        (document, notices)
    }

    /// The document of a binary file that the host sends to no extractor: no words, no
    /// findings, and `entry` as its one `unchecked` entry, with the input's path. The host
    /// calls it for a file that [`Engine::lint_binary`] refused with
    /// [`EngineError::Unsupported`] naming a format, so the file gets `input-unsupported`
    /// with `data.format` (plugin-protocol.md section 5.5.1). The genre and the score are
    /// chosen as for any container without segments, or taken from `read` when the host has
    /// the file's read.
    ///
    /// # Errors
    /// [`EngineError`] when `read` was read from another input, and the errors of genre
    /// selection, as for [`Engine::lint`].
    pub fn binary_unchecked(
        &self,
        input: &BinaryInput<'_>,
        read: Option<&BinaryRead>,
        entry: Notice,
    ) -> LintOutcome {
        let chosen = match read {
            Some(read) => {
                read.check(input)?;
                read.genre.clone()
            }
            None => self.container_genre(input, "")?,
        };
        Ok(self.without_segments(input, &chosen, Effects::unchecked(entry), false))
    }

    /// Lint each segment as its own text run and merge the results into one document.
    fn lint_segments(
        &self,
        input: &BinaryInput<'_>,
        chosen: &ChosenGenre,
        segments: &[ValidSegment],
    ) -> LintOutcome {
        // Each finding with its place in the text the scorers read.
        let mut findings: Vec<(usize, Finding, Finding)> = Vec::new();
        let mut scoring = crate::hooks::SegmentScoring::default();
        // The ceiling counts the dashes in the segments' text as the text path does, not the
        // findings of the dash rule, so it holds when the rule is off.
        let mut counts = Counts {
            unicode_dashes: Some(0),
            ..Counts::default()
        };
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut unchecked = NoticeSet::default();
        let mut notices = NoticeSet::default();
        for (ordinal, segment) in segments.iter().enumerate() {
            let physical = container_span(segment)?;
            let mut text = Input::new(input.path, segment.text())
                .with_kind(Kind::Markdown)
                .with_bom(BomMode::Buffer);
            text.relative_path = input.relative_path;
            text.declared_genre = input.declared_genre;
            text.genre = Some(chosen);
            text.segment_context = Some(segment.context());
            text.skip_scorers = true;
            scoring.push(segment.text());
            let linted = self.lint_outcome(&text)?;
            let document = linted.document;
            if let Some(dashes) = counts.unicode_dashes.as_mut() {
                *dashes += crate::lint::count_unicode_dashes(segment.text(), None);
            }
            counts.words += document.words;
            counts.sentences += document.sentences;
            counts.paragraphs += document.paragraphs;
            seen.extend(
                document
                    .contexts_seen
                    .as_slice()
                    .iter()
                    .map(|t| t.as_str().to_owned()),
            );
            unchecked.extend(document.unchecked);
            notices.extend(linted.notices);
            for mut finding in document.findings {
                let placed = scoring
                    .place(&finding)
                    .map_err(|e| EngineError::Internal(e.to_string()))?;
                // A binary host takes no fix, and a finding with an origin carries none.
                finding.clear_fix();
                // The match range moves to the origin, and `span` becomes the segment's
                // physical span in the container. Line and column stay in the segment text
                // (lint-report.md, Positions of a finding with an origin).
                let mut extent = finding.extent();
                let (start, end) = if let Some(extent) = extent.as_mut() {
                    let local = std::mem::replace(&mut extent.span, physical);
                    (local.start(), local.end())
                } else {
                    let at = line_offset(&linted.lines, finding.start().line());
                    (at, at)
                };
                let range = SegmentRange::new(start, end)
                    .map_err(|e| EngineError::Internal(e.to_string()))?;
                let origin = segment
                    .origin(range)
                    .ok_or_else(|| EngineError::Internal(EnginePhrase::BinaryRange.text()))?;
                let finding = finding.with_extent(extent).with_origin(Some(origin))?;
                findings.push((ordinal, finding, placed));
            }
        }
        findings.sort_by(|(a, fa, _), (b, fb, _)| {
            (a, fa.start(), fa.rule_id().as_str()).cmp(&(b, fb.start(), fb.rule_id().as_str()))
        });
        let contexts_seen = Contexts::new(
            seen.iter()
                .filter_map(|k| ContextTag::new(k.as_str()).ok())
                .collect(),
        )
        .unwrap_or_default();
        let (findings, placed): (Vec<Finding>, Vec<Finding>) =
            findings.into_iter().map(|(_, f, p)| (f, p)).unzip();
        // Once per container, on the segment texts in reading order.
        let scored = self.score_segments(input.path, scoring.text(), &placed);
        if let Some(scored) = &scored {
            unchecked.extend(
                scored
                    .notices
                    .iter()
                    .cloned()
                    .map(|n| n.with_path(input.path))
                    .collect(),
            );
        }
        let mut document = self.scored(
            input.path,
            chosen.0.clone(),
            contexts_seen,
            counts,
            findings,
            unchecked.into_vec(),
        );
        crate::hooks::apply_scores(&mut document, scored);
        Ok((document, notices.into_vec()))
    }
}

/// Counters of the work that merging the results of a container's segments does, for tests
/// that check it is linear. They are per thread, so tests that run side by side do not see
/// each other's work. Ordinary builds carry no counter and each call compiles to nothing.
mod work {
    #[cfg(any(test, feature = "test-counters"))]
    thread_local! {
        static NOTICE_COMPARISONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        static OFFSET_STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        static LOCATOR_TRIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        static EXTRACTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// Record one call of a binary extractor.
    #[cfg(any(test, feature = "test-counters"))]
    pub(super) fn extracted() {
        EXTRACTIONS.set(EXTRACTIONS.get() + 1);
    }

    /// Record one call of a binary extractor.
    #[cfg(not(any(test, feature = "test-counters")))]
    pub(super) const fn extracted() {}

    /// The calls of a binary extractor made so far on this thread. A test lints one
    /// container and reads the difference.
    #[cfg(any(test, feature = "test-counters"))]
    #[must_use]
    pub fn binary_extractions() -> usize {
        EXTRACTIONS.get()
    }

    /// Record one try at a locator for a repeated diagram label name.
    #[cfg(any(test, feature = "test-counters"))]
    pub(super) fn tried() {
        LOCATOR_TRIES.set(LOCATOR_TRIES.get() + 1);
    }

    /// Record one try at a locator for a repeated diagram label name.
    #[cfg(not(any(test, feature = "test-counters")))]
    pub(super) const fn tried() {}

    /// The tries at a locator for a repeated label name made so far on this thread.
    #[cfg(test)]
    pub(super) fn locator_tries() -> usize {
        LOCATOR_TRIES.get()
    }

    /// Record one equality check between two notices.
    #[cfg(any(test, feature = "test-counters"))]
    pub(super) fn compared() {
        NOTICE_COMPARISONS.set(NOTICE_COMPARISONS.get() + 1);
    }

    /// Record one equality check between two notices.
    #[cfg(not(any(test, feature = "test-counters")))]
    pub(super) const fn compared() {}

    /// Record one step of finding where a line starts in a segment.
    #[cfg(any(test, feature = "test-counters"))]
    pub(super) fn stepped() {
        OFFSET_STEPS.set(OFFSET_STEPS.get() + 1);
    }

    /// Record one step of finding where a line starts in a segment.
    #[cfg(not(any(test, feature = "test-counters")))]
    pub(super) const fn stepped() {}

    /// The notice equality checks made so far on this thread while merging the notices of
    /// a container's segments. A test lints one container and reads the difference.
    #[cfg(any(test, feature = "test-counters"))]
    #[must_use]
    pub fn binary_notice_comparisons() -> usize {
        NOTICE_COMPARISONS.get()
    }

    /// The steps made so far on this thread to find where the line of a finding with no
    /// range starts in its segment. A test lints one container and reads the difference.
    #[cfg(any(test, feature = "test-counters"))]
    #[must_use]
    pub fn binary_offset_steps() -> usize {
        OFFSET_STEPS.get()
    }
}

#[cfg(feature = "test-counters")]
pub use work::{binary_extractions, binary_notice_comparisons, binary_offset_steps};

#[cfg(test)]
mod tests {
    use slopvac_model::{GenreRef, GenreResult, GenreSource};

    use super::*;
    use crate::settings::Settings;

    /// A notice that differs from the others by its path.
    fn note(i: usize) -> Notice {
        notice(NoticeLevel::Info, &EngineNotice::BinaryNoSource).with_path(format!("f{i}.docx"))
    }

    #[test]
    fn line_starts_at_many_lines_of_one_segment_take_one_step_each() {
        const LINES: usize = 2000;
        let line = "One two three.\n";
        let text = line.repeat(LINES);
        let lines = Lines::new(&text);
        let before = work::binary_offset_steps();
        let got: Vec<usize> = (2..=LINES).map(|n| line_offset(&lines, n)).collect();
        let steps = work::binary_offset_steps() - before;
        let want: Vec<usize> = (1..LINES).map(|i| i * line.len()).collect();
        assert_eq!(got, want);
        // One indexed step per lookup; a scan from the segment start per lookup takes
        // about LINES * LINES / 2.
        assert_eq!(steps, LINES - 1);
    }

    #[test]
    fn a_notice_set_keeps_the_first_of_equal_notices_in_order_with_linear_comparisons() {
        const DISTINCT: usize = 5000;
        let before = work::binary_notice_comparisons();
        let mut set = NoticeSet::default();
        set.extend((0..DISTINCT).map(note).collect());
        set.extend((0..DISTINCT).rev().map(note).collect());
        let compared = work::binary_notice_comparisons() - before;
        assert_eq!(set.into_vec(), (0..DISTINCT).map(note).collect::<Vec<_>>());
        // Each repeat compares with its first copy, and a hash collision costs one more.
        assert!(
            compared <= 2 * DISTINCT,
            "{compared} comparisons for {DISTINCT} notices added twice"
        );
    }

    /// The locators [`unique_locators`] gives `names`, in order.
    fn give_all(names: &[String]) -> Vec<String> {
        unique_locators(names, LOCATOR_CHARS).expect("every test name has room for a suffix")
    }

    /// A fresh [`Locators`] that holds `names` as taken.
    fn locators_holding(names: &[&str]) -> Locators {
        Locators {
            taken: names.iter().map(|n| (*n).to_owned()).collect(),
            next: HashMap::new(),
        }
    }

    #[rstest::rstest]
    #[case::the_suffix_just_fits(3, Ok("[2]"))]
    #[case::the_suffix_does_not_fit(2, Err(LocatorError::NoRoom))]
    fn a_suffix_wider_than_the_limit_is_refused_not_clamped(
        #[case] limit: usize,
        #[case] expected: Result<&str, LocatorError>,
    ) {
        let mut locators = locators_holding(&["x"]);
        assert_eq!(
            locators.repeat("x", limit).as_deref().map_err(|e| *e),
            expected
        );
    }

    #[rstest::rstest]
    #[case::the_suffix_just_fits(3, Ok(vec!["", "[2]"]))]
    #[case::the_suffix_does_not_fit(2, Err(LocatorError::NoRoom))]
    fn the_pure_function_reports_a_suffix_that_does_not_fit_the_injected_limit(
        #[case] limit: usize,
        #[case] expected: Result<Vec<&str>, LocatorError>,
    ) {
        let names = vec![String::new(), String::new()];
        let expected = expected.map(|v| v.into_iter().map(str::to_owned).collect::<Vec<_>>());
        assert_eq!(unique_locators(&names, limit), expected);
    }

    #[rstest::rstest]
    #[case::no_room(LocatorError::NoRoom, Failure::Budget { budget: BudgetName::Locator, limit: MAX_LOCATOR_CHARS })]
    #[case::ordinal_overflow(LocatorError::OrdinalOverflow, Failure::Malformed)]
    fn a_locator_error_maps_to_a_failure_that_tells_a_limit_from_malformed_bytes(
        #[case] error: LocatorError,
        #[case] expected: Failure,
    ) {
        assert_eq!(error.failure(), expected);
    }

    #[rstest::rstest]
    #[case::one_digit(1, 1, Ok((10, 1021)))]
    #[case::last_width_that_fits_u64(19, 1_000_000_000_000_000_000, Ok((10_000_000_000_000_000_000, 1003)))]
    #[case::first_width_that_overflows_u64(
        20,
        10_000_000_000_000_000_000,
        Err(LocatorError::OrdinalOverflow)
    )]
    fn the_width_of_an_ordinal_run_is_exact(
        #[case] digits: usize,
        #[case] low: u64,
        #[case] expected: Result<(u64, usize), LocatorError>,
    ) {
        assert_eq!(width(digits, low, LOCATOR_CHARS), expected);
    }

    #[test]
    fn a_width_past_the_limit_has_no_room() {
        assert_eq!(width(usize::MAX, 1, usize::MAX), Err(LocatorError::NoRoom));
        assert_eq!(width(1, 1, 2), Err(LocatorError::NoRoom));
    }

    #[test]
    fn a_repeat_of_a_long_name_is_cut_at_a_character_boundary_to_fit_its_suffix() {
        // 1023 characters, so a repeat with `[2]` needs a cut to fit in 1024.
        let name = format!("{}ééé", "a".repeat(1020));
        let stem = format!("{}é", "a".repeat(1020));
        let got = give_all(&[name.clone(), name.clone(), name.clone()]);
        assert_eq!(got, [name, format!("{stem}[2]"), format!("{stem}[3]")]);
        assert!(got.iter().all(|l| l.chars().count() <= 1024));
    }

    #[test]
    fn a_generated_suffix_never_takes_a_later_label_s_own_name() {
        let names = ["X", "X", "X[2]"].map(str::to_owned);
        assert_eq!(give_all(&names), ["X", "X[3]", "X[2]"]);
    }

    #[test]
    fn a_shorter_cut_for_a_wider_suffix_skips_no_free_ordinal_of_a_name() {
        // `long` repeats ten times: `[2]` to `[9]` follow its first 1021 characters, and
        // `[10]` follows its first 1020, which spell `stem`.
        let stem = "a".repeat(1020);
        let long = format!("{stem}bb");
        let mut names = vec![long.clone(); 10];
        names.extend([stem.clone(), stem.clone()]);
        let mut want = vec![long.clone()];
        want.extend((2..10).map(|n| format!("{stem}b[{n}]")));
        want.extend([format!("{stem}[10]"), stem.clone(), format!("{stem}[2]")]);
        assert_eq!(give_all(&names), want);
    }

    /// The `(locator, text)` of each segment the built-in extractor reads from `bytes`, and
    /// none when it fails.
    fn diagram_png_segments(format: BinaryFormat, bytes: &[u8]) -> Vec<(String, String)> {
        let Reply::Read(extraction) = DiagramPng.extract(format, bytes) else {
            return Vec::new();
        };
        extraction
            .segments
            .into_iter()
            .map(|s| (s.locator, s.text))
            .collect()
    }

    #[rstest::rstest]
    #[case::itxt(include_bytes!(
        "../../slopvac-diagrams/tests/fixtures/png/plantuml-1.2026.10-itxt-hello.png"
    ))]
    #[case::ztxt(include_bytes!(
        "../../slopvac-diagrams/tests/fixtures/png/plantuml-1.2018.8-ztxt-hello.png"
    ))]
    fn a_plantuml_png_segment_holds_exactly_its_label_text(#[case] bytes: &[u8]) {
        let want = [
            ("plantuml.sequence/message[Alice -> Bob]", "Hello there"),
            ("plantuml.sequence/note[note]", "A note"),
        ]
        .map(|(l, t)| (l.to_owned(), t.to_owned()));
        assert_eq!(diagram_png_segments(BinaryFormat::PlantumlPng, bytes), want);
    }

    /// Distinct names of 1024 characters that share all but their last three, each given
    /// twice, so every repeat competes for the same cut stem.
    fn long_names_given_twice() -> Vec<String> {
        let names: Vec<String> = (0..900)
            .map(|i| format!("{}{i:03}", "a".repeat(1021)))
            .collect();
        names.iter().chain(&names).cloned().collect()
    }

    /// Names that spell `x[2]` up to `x[901]`, then 900 repeats of `x`.
    fn suffixes_taken_before_the_repeats() -> Vec<String> {
        (2..902)
            .map(|i| format!("x[{i}]"))
            .chain(std::iter::repeat_n("x".to_owned(), 900))
            .collect()
    }

    #[rstest::rstest]
    #[case::long_names_share_a_stem(long_names_given_twice())]
    #[case::suffixes_taken_first(suffixes_taken_before_the_repeats())]
    fn repeated_names_get_unique_locators_in_linear_tries(#[case] names: Vec<String>) {
        let before = work::locator_tries();
        let got = give_all(&names);
        let tries = work::locator_tries() - before;
        assert_eq!(got.iter().collect::<HashSet<_>>().len(), names.len());
        assert!(got.iter().all(|l| l.chars().count() <= LOCATOR_CHARS));
        assert!(
            tries <= 4 * names.len(),
            "{tries} tries for {} names",
            names.len()
        );
    }

    /// An extractor that reads docx and answers nothing.
    struct DocxStub;

    impl BinaryExtractor for DocxStub {
        fn formats(&self) -> &[BinaryFormat] {
            &[BinaryFormat::Docx]
        }

        fn extract(&self, _format: BinaryFormat, _bytes: &[u8]) -> Reply {
            Reply::Read(Extraction::new(ReadOutcome::Empty, Vec::new(), Vec::new()))
        }
    }

    #[test]
    fn a_second_extractor_for_one_format_is_refused_after_the_first_registers() {
        let mut extractors = Extractors::default();
        extractors.add(Arc::new(DocxStub)).unwrap();
        assert!(extractors.find(BinaryFormat::Docx).is_some());
        let err = extractors.add(Arc::new(DocxStub)).unwrap_err();
        assert!(matches!(err, EngineError::Internal(_)), "{err:?}");
        assert_eq!(extractors.list.len(), 1);
    }

    #[test]
    fn the_builtin_extractors_read_every_binary_format() {
        let extractors = Extractors::builtin();
        for &format in BinaryFormat::ALL {
            assert!(extractors.find(format).is_some(), "{}", format.as_str());
        }
    }

    #[test]
    fn a_format_no_extractor_reads_is_unsupported_with_its_id() {
        let settings = Settings::new(
            NonEmptyString::new("normal").unwrap(),
            GenreResult {
                id: GenreRef::new("reference").unwrap(),
                source: GenreSource::Default,
                reasons: Vec::new(),
            },
        );
        let mut engine = Engine::new(Vec::new(), settings).unwrap();
        engine.binary = Extractors::default();
        let input = BinaryInput::new("guide.docx", b"").with_format(BinaryFormat::Docx);
        let err = engine.lint_binary(&input).unwrap_err();
        assert_eq!(
            err,
            EngineError::Unsupported {
                format: Some("docx")
            }
        );
        assert!(err.to_string().contains("docx"));
    }

    /// An engine whose only extractor is [`DocxStub`].
    fn docx_stub_engine() -> Engine {
        docx_stub_engine_of("reference")
    }

    /// An engine whose only extractor is [`DocxStub`] and whose one genre is `genre`.
    fn docx_stub_engine_of(genre: &str) -> Engine {
        let settings = Settings::new(
            NonEmptyString::new("normal").unwrap(),
            GenreResult {
                id: GenreRef::new(genre).unwrap(),
                source: GenreSource::Default,
                reasons: Vec::new(),
            },
        );
        let mut engine = Engine::new(Vec::new(), settings).unwrap();
        engine.binary = Extractors {
            list: vec![Arc::new(DocxStub)],
            ambiguous: HashMap::new(),
        };
        engine
    }

    #[test]
    fn a_read_detects_the_genre_and_lints_with_one_extraction() {
        let engine = docx_stub_engine();
        let input = BinaryInput::new("guide.docx", b"PK").with_format(BinaryFormat::Docx);
        let before = work::binary_extractions();
        let read = engine.read_binary(&input).unwrap();
        let genre = engine.detect_binary_genre(&input, &read).unwrap();
        let (document, _) = engine.lint_binary_read(&input, &read).unwrap();
        assert_eq!(work::binary_extractions() - before, 1);
        assert_eq!(document.genre, genre);
    }

    /// A resolved extractor whose host fails every request with `code`.
    struct FailingHost(&'static str);

    impl BinaryExtractor for FailingHost {
        fn formats(&self) -> &[BinaryFormat] {
            &[BinaryFormat::Docx]
        }

        fn extract(&self, _format: BinaryFormat, _bytes: &[u8]) -> Reply {
            Reply::Failed(Failure::Malformed)
        }

        fn source(&self) -> Extractor {
            Extractor::Plugin
        }

        fn try_extract(
            &self,
            _format: BinaryFormat,
            _bytes: &[u8],
            _deadline: Deadline,
        ) -> Result<Reply, HookFailure> {
            Err(HookFailure::new(self.0))
        }
    }

    #[rstest::rstest]
    #[case::too_large("message-too-large")]
    #[case::timeout("plugin-timeout")]
    #[case::invalid("plugin-output-invalid")]
    #[case::exited("plugin-exited")]
    fn a_host_failure_of_a_resolved_extractor_is_the_documents_one_unchecked_entry(
        #[case] code: &'static str,
    ) {
        let engine = docx_stub_engine()
            .with_resolved_binary_extractor(BinaryFormat::Docx, Box::new(FailingHost(code)))
            .unwrap();
        let input = BinaryInput::new("guide.docx", b"PK").with_format(BinaryFormat::Docx);
        let (document, _) = engine.lint_binary(&input).unwrap();
        let codes: Vec<&str> = document.unchecked.iter().map(|n| n.code.as_str()).collect();
        assert_eq!(codes, [code]);
        assert!(
            !document.unchecked[0].message.as_str().contains(code),
            "the code is the entry's code, not repeated in its text"
        );
    }

    #[test]
    fn an_ambiguous_format_goes_to_no_extractor_and_names_its_hooks_and_key() {
        let engine = docx_stub_engine().with_ambiguous_binary_format(
            BinaryFormat::Docx,
            vec!["acme:office".to_owned(), "core:office".to_owned()],
        );
        let input = BinaryInput::new("guide.docx", b"PK").with_format(BinaryFormat::Docx);
        let before = work::binary_extractions();
        let (document, notices) = engine.lint_binary(&input).unwrap();
        assert_eq!(work::binary_extractions() - before, 0);
        assert!(notices.is_empty(), "{notices:?}");
        assert_eq!(document.unchecked.len(), 1);
        let entry = &document.unchecked[0];
        assert_eq!(entry.code.as_str(), "binary-format-ambiguous");
        let text = entry.message.as_str();
        for named in ["`acme:office`", "`core:office`", "`formats.docx`"] {
            assert!(text.contains(named), "{named} not in {text}");
        }
    }

    #[test]
    fn a_read_is_refused_for_other_bytes() {
        let engine = docx_stub_engine();
        let read_from = BinaryInput::new("guide.docx", b"PK").with_format(BinaryFormat::Docx);
        let other = BinaryInput::new("guide.docx", b"PQ").with_format(BinaryFormat::Docx);
        let read = engine.read_binary(&read_from).unwrap();
        let want = EngineError::Internal(EnginePhrase::BinaryReadMismatch.text());
        assert_eq!(engine.detect_binary_genre(&other, &read).unwrap_err(), want);
        assert_eq!(engine.lint_binary_read(&other, &read).unwrap_err(), want);
    }

    /// A read of the same bytes under another format would hand the segments of one format
    /// to the lint of another.
    #[test]
    fn a_read_is_refused_for_the_same_bytes_in_another_format() {
        let engine = docx_stub_engine();
        let read_from = BinaryInput::new("guide.docx", b"PK").with_format(BinaryFormat::Docx);
        let other = BinaryInput::new("guide.docx", b"PK").with_format(BinaryFormat::Pptx);
        let read = engine.read_binary(&read_from).unwrap();
        let want = EngineError::Internal(EnginePhrase::BinaryReadMismatch.text());
        assert_eq!(engine.detect_binary_genre(&other, &read).unwrap_err(), want);
        assert_eq!(engine.lint_binary_read(&other, &read).unwrap_err(), want);
    }

    /// The lint takes the genre the read chose, not a second detection by the linting engine.
    #[test]
    fn a_read_is_linted_with_the_genre_it_chose() {
        let probe = docx_stub_engine_of("reference");
        let linter = docx_stub_engine_of("informal");
        let input = BinaryInput::new("guide.docx", b"PK").with_format(BinaryFormat::Docx);
        let read = probe.read_binary(&input).unwrap();
        let genre = probe.detect_binary_genre(&input, &read).unwrap();
        let (document, _) = linter.lint_binary_read(&input, &read).unwrap();
        assert_eq!(genre.id.as_str(), "reference");
        assert_eq!(document.genre, genre);
    }

    proptest::proptest! {
        #[test]
        fn each_locator_is_unique_and_each_first_name_is_kept(
            names in proptest::collection::vec("x(\\[[1-3]\\]){0,2}", 0..40),
        ) {
            let got = give_all(&names);
            proptest::prop_assert_eq!(&got, &give_all(&names));
            let originals: HashSet<&String> = names.iter().collect();
            let mut firsts = HashSet::new();
            let mut given = HashSet::new();
            for (name, locator) in names.iter().zip(&got) {
                if firsts.insert(name) {
                    proptest::prop_assert_eq!(locator, name);
                } else {
                    proptest::prop_assert!(
                        !originals.contains(locator),
                        "a repeat of {} takes the name {}", name, locator
                    );
                }
                proptest::prop_assert!(given.insert(locator), "{} given twice", locator);
            }
        }
    }
}
