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
//! An extractor implements [`BinaryExtractor`]. The engine ships one for the PNG formats
//! whose decoder `slopvac-diagrams` has, and [`Engine::with_binary_extractors`] registers
//! the others.

use std::collections::BTreeSet;
use std::sync::Arc;

use slopvac_diagrams::{ExtractionStatus, Format as DiagramFormat, Fragment};
use slopvac_extract::{
    BinaryFormat, BudgetName, ByteSpan, DeclineReason, Detection, Evidence, Extraction, Extractor,
    Failure, MainContentType, NameClass, Outcome, ReadOutcome, Reply, Segment, Signature,
    ValidSegment, ValidationError, ZipProbe, classify_name, resolve, validate,
};
use slopvac_model::{
    BomMode, ContextTag, Contexts, Finding, KebabName, NonEmptyString, Notice, NoticeData,
    NoticeLevel, NoticeMessage, SegmentRange,
};

use crate::lint::{ChosenGenre, Counts, Engine, EngineError, Input, Kind, LintOutcome, notice};
use crate::messages::{EngineNotice, EnginePhrase, EngineText};

/// One binary file to lint.
///
/// Build one with [`BinaryInput::new`] and the `with_*` setters. The struct is
/// `#[non_exhaustive]`, so a new field is not a breaking change for callers.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct BinaryInput<'a> {
    /// The path, as shown in the report. Its suffix picks the candidate format.
    pub path: &'a str,
    /// The whole file.
    pub bytes: &'a [u8],
    /// The format the host detected already. When unset, the engine detects it from the
    /// name and the bytes by the rules of plugin-protocol.md section 5.5.1.
    pub format: Option<BinaryFormat>,
    /// The path relative to the project root, for matching `[[genres]]` file patterns.
    pub relative_path: Option<&'a str>,
    /// The genre the document declares, as for [`Input::declared_genre`].
    pub declared_genre: Option<&'a str>,
}

impl<'a> BinaryInput<'a> {
    /// A binary file whose format the engine detects.
    #[must_use]
    pub const fn new(path: &'a str, bytes: &'a [u8]) -> Self {
        Self {
            path,
            bytes,
            format: None,
            relative_path: None,
            declared_genre: None,
        }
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
}

/// An extractor that reads binary files of some formats and returns their prose as
/// segments. It is the native side of the `binary-extractor` contract (plugin-protocol.md
/// section 5.5): the engine checks every reply with the shared validator.
pub trait BinaryExtractor: Send + Sync {
    /// The formats it reads.
    fn formats(&self) -> &[BinaryFormat];

    /// Read one file of `format`. A failure returns no segments.
    fn extract(&self, format: BinaryFormat, bytes: &[u8]) -> Reply;

    /// Who produced the output, which decides the code of a validation failure. A
    /// first-party extractor keeps the default.
    fn source(&self) -> Extractor {
        Extractor::BuiltIn
    }
}

/// The binary extractors of one engine, at most one per format.
#[derive(Clone)]
pub(crate) struct Extractors {
    list: Vec<Arc<dyn BinaryExtractor>>,
}

impl Extractors {
    /// The extractors the engine ships.
    pub(crate) fn builtin() -> Self {
        Self {
            list: vec![Arc::new(DiagramPng)],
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

    /// The extractor that reads `format`.
    fn find(&self, format: BinaryFormat) -> Option<&dyn BinaryExtractor> {
        self.list
            .iter()
            .find(|e| e.formats().contains(&format))
            .map(AsRef::as_ref)
    }
}

/// The built-in extractor for the PNG formats that `slopvac-diagrams` decodes. Each label
/// is one segment: the locator is the fragment's logical name, such as
/// `drawio/Page-1/node[2]`, and the part names the text chunk, such as `tEXt:mxfile`.
struct DiagramPng;

/// The PNG formats with a decoder, and their diagram format and chunk keyword.
// STUB(slopvac-8l4.20.5): `excalidraw-png` joins this list when its decoder lands.
// STUB(slopvac-8l4.20.6): `plantuml-png` joins this list when its decoder lands.
const PNG_FORMATS: &[(BinaryFormat, DiagramFormat, &str)] =
    &[(BinaryFormat::DrawioPng, DiagramFormat::DrawioPng, "mxfile")];

/// The formats [`DiagramPng`] reads, in the order of [`PNG_FORMATS`].
const PNG_READS: &[BinaryFormat] = &[BinaryFormat::DrawioPng];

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
                let segments: Vec<Segment> = extraction
                    .fragments
                    .iter()
                    .filter_map(|f| label_segment(bytes, keyword, f))
                    .collect();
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

/// The segment of one diagram label, or `None` for a label with no text.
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
    Some(Segment::new(
        part,
        fragment.logical.clone(),
        ByteSpan::new(
            u64::try_from(fragment.span.start).ok()?,
            u64::try_from(fragment.span.end).ok()?,
        ),
        text,
        slopvac_diagrams::CONTEXT,
        LABEL_ROLE,
    ))
}

/// What detection decided before any extractor runs.
enum Detected {
    /// The resolution of the name and the evidence.
    Resolved(Detection),
    /// A plain `.png` whose chunk stream failed the check.
    PngFailed(ExtractionStatus),
}

/// Detect the format of `bytes` named `path` (plugin-protocol.md section 5.5.1). It reads
/// only the signature, the two markers of a ZIP package and the text-chunk keywords of a
/// plain `.png`.
fn detect(path: &str, bytes: &[u8]) -> Detected {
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
        Signature::Zip => Evidence::Zip(zip_probe(bytes)),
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
/// under its contract limits. A package that the reader refuses gives an unfinished probe:
/// the host did not read `[Content_Types].xml`, which never selects a format.
fn zip_probe(bytes: &[u8]) -> ZipProbe {
    let Ok(markers) = slopvac_office::probe_markers(bytes, &slopvac_office::Limits::default())
    else {
        return ZipProbe::new().with_content_types(MainContentType::Unread);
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
    probe
}

/// What a binary file adds to the report besides its findings.
#[derive(Default)]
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

/// Push each notice of `from` that `into` does not hold yet, in order.
fn union(into: &mut Vec<Notice>, from: Vec<Notice>) {
    for n in from {
        if !into.iter().any(|m| {
            work::compared();
            *m == n
        }) {
            into.push(n);
        }
    }
}

/// The byte offset where 1-based `line` starts in `text`, with the line terminators of the
/// positions contract (LF, CRLF and a lone CR).
fn line_start(text: &str, line: usize) -> usize {
    let bytes = text.as_bytes();
    let mut seen = 1;
    let mut i = 0;
    while seen < line && i < bytes.len() {
        work::stepped();
        match bytes[i] {
            b'\n' => seen += 1,
            b'\r' => {
                if bytes.get(i + 1) == Some(&b'\n') {
                    i += 1;
                }
                seen += 1;
            }
            _ => {}
        }
        i += 1;
    }
    i.min(text.len())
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
    /// extractor wins a format by order.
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

    /// Lint one binary file and return its document and run-level notices.
    ///
    /// Each segment the extractor returns is linted as its own text run: directives,
    /// exclusions and context tags hold within the segment. The genre is chosen once for
    /// the container, and the findings of all segments make one document, sorted by segment,
    /// then position, then rule id, and scored once. Every finding carries an
    /// `origin` and no fix.
    ///
    /// A detection or outcome that ends the document without segments gives a document with
    /// no words and no findings, with its entry in [`slopvac_model::Document::unchecked`] or its `info`
    /// notice among the returned notices (plugin-protocol.md section 5.5.4).
    ///
    /// # Errors
    /// [`EngineError::Unsupported`] for a format that no extractor of this engine reads, a
    /// format slopvac does not read, or a name that gives no binary format, and the errors of
    /// [`Engine::lint`] for a segment.
    pub fn lint_binary(&self, input: &BinaryInput<'_>) -> LintOutcome {
        let format = match input.format {
            Some(format) => format,
            None => match detect(input.path, input.bytes) {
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
                    return self.without_segments(input, detection_effects(detection));
                }
                Detected::PngFailed(status) => {
                    return self.without_segments(input, png_effects(status)?);
                }
            },
        };
        let Some(extractor) = self.binary.find(format) else {
            return Err(EngineError::Unsupported {
                format: Some(format.as_str()),
            });
        };
        let reply = extractor.extract(format, input.bytes);
        let byte_length = u64::try_from(input.bytes.len()).unwrap_or(u64::MAX);
        let validated = match validate(byte_length, reply, extractor.source()) {
            Ok(Outcome::Read(validated)) => validated,
            Ok(Outcome::Failed(failure)) => {
                return self.without_segments(input, failure_effects(&failure)?);
            }
            // An outcome added later is not read until this match learns it.
            Ok(_) => {
                return self.without_segments(
                    input,
                    Effects::unchecked(malformed_entry(EnginePhrase::BinaryNotRead.text())?),
                );
            }
            Err(error) => return self.without_segments(input, invalid_effects(&error)?),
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
            ReadOutcome::Extracted => self.lint_segments(input, validated.segments())?,
            ReadOutcome::NoSource => self.without_segments(input, no_source_effects(input.path))?,
            // `Empty`, or an outcome added later with no segments.
            _ => self.without_segments(input, Effects::default())?,
        };
        union(&mut notices, skipped);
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

    /// The document of a container that ends without segments: no words, no findings and
    /// the effects of its outcome.
    fn without_segments(&self, input: &BinaryInput<'_>, effects: Effects) -> LintOutcome {
        let (genre, _) = self.container_genre(input, "")?;
        let mut unchecked = effects.unchecked;
        let mut notices = effects.notices;
        for n in unchecked.iter_mut().chain(notices.iter_mut()) {
            n.path = Some(input.path.to_owned());
        }
        let document = self.scored(
            input.path,
            genre,
            Contexts::default(),
            Counts::default(),
            Vec::new(),
            unchecked,
        );
        Ok((document, notices))
    }

    /// Lint each segment as its own text run and merge the results into one document.
    fn lint_segments(&self, input: &BinaryInput<'_>, segments: &[ValidSegment]) -> LintOutcome {
        let joined = segments
            .iter()
            .map(ValidSegment::text)
            .collect::<Vec<_>>()
            .join("\n\n");
        let chosen = self.container_genre(input, &joined)?;
        let mut findings: Vec<(usize, Finding)> = Vec::new();
        let mut counts = Counts::default();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut unchecked = Vec::new();
        let mut notices = Vec::new();
        for (ordinal, segment) in segments.iter().enumerate() {
            let mut text = Input::new(input.path, segment.text())
                .with_kind(Kind::Markdown)
                .with_bom(BomMode::Buffer);
            text.relative_path = input.relative_path;
            text.declared_genre = input.declared_genre;
            text.genre = Some(&chosen);
            let linted = self.lint_outcome(&text)?;
            let document = linted.document;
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
            union(&mut unchecked, document.unchecked);
            union(&mut notices, linted.notices);
            for mut finding in document.findings {
                // A binary host takes no fix, and a finding with an origin carries none.
                finding.fix = None;
                let (start, end) = finding.extent.map_or_else(
                    || {
                        let at = line_start(segment.text(), finding.start.line());
                        (at, at)
                    },
                    |e| (e.span.start(), e.span.end()),
                );
                let range = SegmentRange::new(start, end)
                    .map_err(|e| EngineError::Internal(e.to_string()))?;
                finding.origin = Some(
                    segment
                        .origin(range)
                        .ok_or_else(|| EngineError::Internal(EnginePhrase::BinaryRange.text()))?,
                );
                findings.push((ordinal, finding));
            }
        }
        findings.sort_by(|(a, fa), (b, fb)| {
            (a, fa.start, fa.rule_id.as_str()).cmp(&(b, fb.start, fb.rule_id.as_str()))
        });
        let contexts_seen = Contexts::new(
            seen.iter()
                .filter_map(|k| ContextTag::new(k.as_str()).ok())
                .collect(),
        )
        .unwrap_or_default();
        let document = self.scored(
            input.path,
            chosen.0,
            contexts_seen,
            counts,
            findings.into_iter().map(|(_, f)| f).collect(),
            unchecked,
        );
        Ok((document, notices))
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
pub use work::{binary_notice_comparisons, binary_offset_steps};
