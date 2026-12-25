//! Extract label text from diagram sources.
//!
//! Experimental. Each extractor turns a diagram into [`Fragment`]s: short runs of
//! label text with the byte range they came from. The rules lint a fragment as a
//! label, not as a sentence. The shape mirrors the `Segment` of the plugin
//! protocol (`span`, `context`, `text`) so the same extractors can sit behind
//! `extractor/extract` later.
//!
//! # Input size
//!
//! The crate does not cap its input. The caller must pass at most
//! 64 MiB (`slopvac_fs::MAX_DOCUMENT_BYTES`) of text, and each slopvac entry point enforces
//! that cap before it calls in. The caps are listed in `docs/contract/policies.md`.
//!
//! # Limits
//!
//! A logical location repeats an identifier in every fragment, so the crate bounds what
//! one extraction retains:
//!
//! - An identifier or page name is cut to [`MAX_IDENT_CHARS`] characters (128) in a logical
//!   location, on a character boundary, and ends in `…` when it was cut.
//! - An extraction keeps at most [`MAX_FRAGMENTS`] fragments (100,000) and
//!   [`MAX_RETAINED_BYTES`] bytes (16 MiB) of `logical` plus `text` summed over its
//!   fragments. Past either cap, the extractor stops reading and the status is
//!   [`ExtractionStatus::BudgetExhausted`], which names the cap in a [`BudgetHit`].
//!
//! The retained bytes of one extraction therefore grow linearly with its input. draw.io
//! has its own limits on inflated bytes (32 MiB) and XML nodes (1,000,000) per file.
//!
//! # PNG input
//!
//! A PNG can embed a diagram source in a text chunk. A chunk walker reads it for
//! [`sniff_png`] and for [`extract_bytes`] with [`Format::DrawioPng`],
//! [`Format::ExcalidrawPng`] and [`Format::PlantUmlPng`]. It checks the PNG
//! signature and the CRC of every chunk, and it reads the chunk stream up to `IEND` before
//! it uses the source, so a bad chunk after the source still fails the file. The first
//! chunk must be the one `IHDR`, of 13 bytes, and a run of consecutive `IDAT` chunks must
//! come before an empty `IEND`. Bytes after `IEND` are ignored. It reads `tEXt`, `zTXt` and
//! `iTXt` chunks. The keyword `mxfile`
//! marks draw.io, `application/vnd.excalidraw+json` in `tEXt` marks Excalidraw, and
//! `plantuml` marks `PlantUML`. Other text chunks, such as `Software`, are ignored.
//!
//! The walker caps each PNG, and a breach is [`ExtractionStatus::BudgetExhausted`] with
//! the cap named in the [`BudgetHit`]:
//!
//! - `png-chunks`: at most 10,000 chunks, `IEND` included.
//! - `png-chunk`: at most 16 MiB of data in one text chunk, before inflation.
//! - `png-inflated`: at most 32 MiB inflated from the source chunk. The draw.io pages
//!   inside it inflate against the same 32 MiB, and so does the zlib stream inside an
//!   Excalidraw wrapper.
//!
//! A `PlantUML` chunk holds the raw source, then a trailer with the version. The text is
//! read up to the end of its last `@end` line outside a comment, as a `.puml` file.
//!
//! The outcomes of a PNG extraction:
//!
//! - [`ExtractionStatus::Ok`]: the source was read. It may hold no labels.
//! - [`ExtractionStatus::NoSource`]: a valid PNG with no source chunk for the format.
//! - [`ExtractionStatus::Malformed`]: the PNG breaks its format, as [`sniff_png`] lists, or
//!   the source does not decode: a corrupt zlib stream, invalid UTF-8 in `iTXt`, invalid
//!   percent encoding, XML that does not parse or whose DOCTYPE has an internal subset, an
//!   Excalidraw wrapper that does not decode to a scene, or a `PlantUML` text with no
//!   `@start` line or no `@end` line after it, or whose markers do not pair up.
//! - [`ExtractionStatus::BudgetExhausted`]: a cap above, or a draw.io cap.
//! - [`ExtractionStatus::Unsupported`]: a `PlantUML` source of a type the crate does not
//!   read, such as `@startmindmap`.
#![warn(clippy::indexing_slicing, clippy::string_slice)]
#![allow(
    clippy::indexing_slicing,
    clippy::string_slice,
    reason = "TEMPORARY: burn-down in slopvac-8l4.3.50"
)]
#![allow(
    clippy::allow_attributes_without_reason,
    clippy::expect_used,
    reason = "TEMPORARY: burn-down in slopvac-8l4.3.50"
)]

mod drawio;
mod excalidraw;
mod fences;
mod json;
mod mermaid;
mod messages;
mod plantuml;
mod png;
mod prolog;
mod scan;
mod signals;
mod sink;

pub use fences::{DiagramBlock, extract_fenced, find_markdown_blocks, find_mdx_blocks};
pub use messages::{message_entries, phrase_entries};
pub use signals::{
    PACK, ProseAnalysis, ProseBlock, Signal, SignalHit, check_labels, check_prose,
    check_prose_analysed,
};
#[cfg(feature = "test-counters")]
#[doc(hidden)]
pub use signals::{label_word_reads, paragraph_splits, prose_analyses};
pub use sink::{MAX_FRAGMENTS, MAX_IDENT_CHARS, MAX_RETAINED_BYTES};

use std::ops::Range;

use crate::messages::DiagramPhrase;

/// What a fragment is in the diagram. Rules use it for exceptions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    /// A node, state, participant, entity or action.
    Node,
    /// A label on an edge, transition, relationship or flow.
    Edge,
    /// A message between sequence participants.
    Message,
    /// A note or annotation attached to a component.
    Note,
    /// A subgraph, lane, package or other container title.
    Group,
    /// The title or description of the whole diagram.
    Title,
    /// A free text box, such as a legend.
    Text,
    /// A class member or an entity attribute.
    Member,
}

impl Role {
    /// The role name used in logical locations.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Role::Node => "node",
            Role::Edge => "edge",
            Role::Message => "message",
            Role::Note => "note",
            Role::Group => "group",
            Role::Title => "title",
            Role::Text => "text",
            Role::Member => "member",
        }
    }
}

/// The context tag every diagram fragment carries.
pub const CONTEXT: &str = "diagram-label";

/// One run of label text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fragment {
    /// Half-open byte range in the host file.
    pub span: Range<usize>,
    /// The converted text when it differs from the bytes in `span`.
    pub text: Option<String>,
    /// What the label is.
    pub role: Role,
    /// A stable name for SARIF logical locations, such as `mermaid.flowchart/node[A]`.
    pub logical: String,
    /// Whether the fragment joins the lines of a multi-line block, such as a `PlantUML` note or
    /// action, with `\n`. A code token in such a block exempts only the words up to its nearest
    /// line breaks.
    pub joined: bool,
}

impl Fragment {
    /// Whether an edit can replace `span` byte for byte.
    #[must_use]
    pub fn fixable(&self) -> bool {
        self.text.is_none()
    }
}

/// The limit that stopped an extraction.
///
/// Both fields are fixed values, never source text, so a caller may show them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct BudgetHit {
    /// The cap name: `fragments`, `retained-bytes`, `inflated-bytes`, `xml-nodes`,
    /// `xml-attributes`, `png-chunks`, `png-chunk` or `png-inflated`.
    pub cap: &'static str,
    /// The cap value: a count for `fragments`, `xml-nodes`, `xml-attributes` and
    /// `png-chunks`, bytes for the others.
    pub limit: u64,
}

impl BudgetHit {
    pub(crate) const fn new(cap: &'static str, limit: u64) -> Self {
        BudgetHit { cap, limit }
    }
}

/// Whether an extraction read the whole diagram.
///
/// A reason is a fixed phrase. It never holds source text, so callers may show it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum ExtractionStatus {
    /// The diagram was read in full. It may hold no labels.
    #[default]
    Ok,
    /// The diagram type or container is not one this crate reads.
    Unsupported(&'static str),
    /// The input is not a well-formed diagram of its format.
    Malformed(&'static str),
    /// A size or work limit stopped the read.
    BudgetExhausted(BudgetHit),
    /// A valid container holds no source for the requested format, such as a
    /// `.drawio.png` with no `mxfile` chunk.
    ///
    /// It is a failure: the caller decides from the file name whether a missing source
    /// leaves the run incomplete.
    NoSource,
}

impl ExtractionStatus {
    /// Whether the extraction cannot establish that the diagram is clean.
    #[must_use]
    pub const fn is_failure(self) -> bool {
        !matches!(self, ExtractionStatus::Ok)
    }

    /// The fixed reason of a failure, or `None` for [`ExtractionStatus::Ok`].
    ///
    /// For [`ExtractionStatus::BudgetExhausted`] it is a general phrase. The
    /// [`BudgetHit`] names the cap and its limit.
    #[must_use]
    pub const fn reason(self) -> Option<&'static str> {
        match self {
            ExtractionStatus::Ok => None,
            ExtractionStatus::Unsupported(r) | ExtractionStatus::Malformed(r) => Some(r),
            ExtractionStatus::BudgetExhausted(_) => Some(DiagramPhrase::BudgetReached.as_static()),
            ExtractionStatus::NoSource => Some(DiagramPhrase::NoDiagramSource.as_static()),
        }
    }
}

/// The result of extracting one diagram.
///
/// When `status` is a failure, `fragments` holds what was read before the failure and
/// the diagram is not fully checked.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Extraction {
    /// The diagram type, such as `flowchart`. `None` when it is unsupported.
    pub diagram: Option<String>,
    /// Fragments in source order, up to the limits in the crate docs.
    pub fragments: Vec<Fragment>,
    /// Whether the diagram was read in full.
    pub status: ExtractionStatus,
}

impl Extraction {
    /// An extraction that read nothing and failed with `status`.
    pub(crate) fn failed(status: ExtractionStatus) -> Self {
        Extraction {
            status,
            ..Extraction::default()
        }
    }
}

/// A diagram source format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// Mermaid text.
    Mermaid,
    /// `PlantUML` text.
    PlantUml,
    /// An Excalidraw JSON scene.
    Excalidraw,
    /// A draw.io file (`.drawio`, `.dio`), plain or compressed.
    Drawio,
    /// A `.drawio.svg` file that embeds the diagram in its `content` attribute.
    DrawioSvg,
    /// A `.drawio.png` file that embeds the diagram in a text chunk. Binary input.
    DrawioPng,
    /// An `.excalidraw.png` file that embeds the scene in a `tEXt` chunk. Binary input.
    ExcalidrawPng,
    /// A PNG that `PlantUML` wrote with its source in a text chunk. Binary input.
    ///
    /// No file name marks it, so only [`sniff_png`] picks it.
    PlantUmlPng,
}

impl Format {
    /// Pick a format from a fenced-code language word.
    #[must_use]
    pub fn from_lang(lang: &str) -> Option<Format> {
        match lang.to_ascii_lowercase().as_str() {
            "mermaid" => Some(Format::Mermaid),
            "plantuml" | "puml" => Some(Format::PlantUml),
            _ => None,
        }
    }

    /// Pick a format from a file name, or `None` when it is not a diagram.
    #[must_use]
    pub fn from_path(path: &str) -> Option<Format> {
        let name = std::path::Path::new(path)
            .file_name()?
            .to_str()?
            .to_ascii_lowercase();
        if name.ends_with(".drawio.svg") {
            return Some(Format::DrawioSvg);
        }
        if name.ends_with(".drawio.png") {
            return Some(Format::DrawioPng);
        }
        if name.ends_with(".excalidraw.png") {
            return Some(Format::ExcalidrawPng);
        }
        let ext = std::path::Path::new(path).extension()?.to_str()?;
        match ext.to_ascii_lowercase().as_str() {
            "drawio" | "dio" => Some(Format::Drawio),
            "mmd" | "mermaid" => Some(Format::Mermaid),
            "puml" | "plantuml" | "pu" | "wsd" | "iuml" => Some(Format::PlantUml),
            "excalidraw" => Some(Format::Excalidraw),
            _ => None,
        }
    }
}

/// A source line without its terminator.
pub(crate) struct SourceLine<'a> {
    /// Byte offset of the line start.
    pub(crate) start: usize,
    /// The line text, terminator excluded.
    pub(crate) text: &'a str,
}

/// Split text into lines at LF, CRLF and a CR that does not precede LF
/// (positions contract, section "Line terminators"), one at a time without a table.
/// Offsets address the original bytes.
pub(crate) fn line_iter(src: &str) -> LineIter<'_> {
    line_iter_from(src, 0)
}

/// The lines of [`line_iter`] from the line that starts at byte `start` of `src`. Offsets
/// still address `src`.
pub(crate) fn line_iter_from(src: &str, start: usize) -> LineIter<'_> {
    LineIter { src, start }
}

#[cfg(feature = "test-counters")]
thread_local! {
    /// The largest per-line table built on this thread since the last read, in bytes.
    static LINE_TABLE_PEAK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The largest table with an entry per source line that an extraction on this thread built
/// since the last call, in bytes of its allocation, and reset the count. A test that
/// extracts a line-dense source and compares this with the input length shows whether the
/// memory an extractor holds per input byte stays a small constant.
#[cfg(feature = "test-counters")]
#[doc(hidden)]
#[must_use]
pub fn take_line_table_bytes() -> usize {
    LINE_TABLE_PEAK.with(|peak| peak.replace(0))
}

#[cfg(feature = "test-counters")]
thread_local! {
    /// The work the extractions on this thread did since the last read.
    static EXTRACTION_WORK: std::cell::Cell<ExtractionWork> =
        const { std::cell::Cell::new(ExtractionWork { searched: 0, steps: 0 }) };
}

/// The work the `PlantUML` and Mermaid extractors did, which a test reads to check that an
/// extraction stops at the fragment cap instead of scanning the rest of its source.
#[cfg(feature = "test-counters")]
#[doc(hidden)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ExtractionWork {
    /// Bytes that line searches examined.
    pub searched: usize,
    /// Units of dispatch work: statements for Mermaid, and for `PlantUML` the lines read, the
    /// bodies detected and the bytes that label scans examined.
    pub steps: usize,
}

/// The work that extractions on this thread did since the last call, and reset the count.
#[cfg(feature = "test-counters")]
#[doc(hidden)]
#[must_use]
pub fn take_extraction_work() -> ExtractionWork {
    EXTRACTION_WORK.with(std::cell::Cell::take)
}

/// Add the work of one extraction to the count a test reads.
#[cfg(feature = "test-counters")]
fn note_work(searched: usize, steps: usize) {
    EXTRACTION_WORK.with(|work| {
        let mut sum = work.get();
        sum.searched += searched;
        sum.steps += steps;
        work.set(sum);
    });
}

#[cfg(not(feature = "test-counters"))]
fn note_work(_searched: usize, _steps: usize) {}

/// Record a table of `capacity` entries of `T` built from the lines of a source.
#[cfg(feature = "test-counters")]
pub(crate) fn note_line_table<T>(capacity: usize) {
    let bytes = capacity.saturating_mul(std::mem::size_of::<T>());
    LINE_TABLE_PEAK.with(|peak| peak.set(peak.get().max(bytes)));
}

/// The iterator of [`line_iter`].
pub(crate) struct LineIter<'a> {
    src: &'a str,
    /// Byte offset of the next line start.
    start: usize,
}

impl LineIter<'_> {
    /// Byte offset where the next line starts: the source length after the last line.
    pub(crate) fn next_start(&self) -> usize {
        self.start
    }
}

impl<'a> Iterator for LineIter<'a> {
    type Item = SourceLine<'a>;

    fn next(&mut self) -> Option<SourceLine<'a>> {
        let bytes = self.src.as_bytes();
        let start = self.start;
        if start >= bytes.len() {
            return None;
        }
        let mut pos = start;
        while pos < bytes.len() {
            let terminator = match bytes[pos] {
                b'\r' if bytes.get(pos + 1) == Some(&b'\n') => 2,
                b'\n' | b'\r' => 1,
                _ => {
                    pos += 1;
                    continue;
                }
            };
            self.start = pos + terminator;
            return Some(SourceLine {
                start,
                text: &self.src[start..pos],
            });
        }
        self.start = bytes.len();
        Some(SourceLine {
            start,
            text: &self.src[start..],
        })
    }
}

/// Extract the fragments of a text diagram source whose first byte sits at `base` in the host file.
///
/// A binary format (`DrawioPng`, `ExcalidrawPng`, `PlantUmlPng`) is unsupported here; use
/// [`extract_bytes`].
#[must_use]
pub fn extract(format: Format, source: &str, base: usize) -> Extraction {
    match format {
        Format::Mermaid => mermaid::extract(source, base),
        Format::PlantUml => plantuml::extract(source, base),
        Format::Excalidraw => excalidraw::extract(source, base),
        Format::Drawio => drawio::extract_xml(source, base),
        Format::DrawioSvg => drawio::extract_svg(source, base),
        Format::DrawioPng | Format::ExcalidrawPng | Format::PlantUmlPng => Extraction::failed(
            ExtractionStatus::Unsupported(DiagramPhrase::BinaryNeedsBytes.as_static()),
        ),
    }
}

/// Extract the fragments of a file given as bytes. Text formats must be UTF-8.
#[must_use]
pub fn extract_bytes(format: Format, bytes: &[u8], base: usize) -> Extraction {
    match format {
        Format::DrawioPng => return drawio::extract_png(bytes, base),
        Format::ExcalidrawPng => return excalidraw::extract_png(bytes, base),
        Format::PlantUmlPng => return plantuml::extract_png(bytes, base),
        Format::Mermaid
        | Format::PlantUml
        | Format::Excalidraw
        | Format::Drawio
        | Format::DrawioSvg => {}
    }
    std::str::from_utf8(bytes).map_or_else(
        |_| {
            Extraction::failed(ExtractionStatus::Malformed(
                DiagramPhrase::NotUtf8.as_static(),
            ))
        },
        |s| extract(format, s, base),
    )
}

/// Check a PNG and name the diagram source format it embeds, without decoding the source.
///
/// The check reads the whole chunk stream up to `IEND`: the signature, every chunk CRC, the
/// chunk count and text chunk caps, and the keyword and compression fields of every
/// `tEXt`, `zTXt` and `iTXt` chunk. It inflates nothing, so a corrupt compressed payload or
/// one that inflates past the budget shows only when [`extract_bytes`] reads it.
///
/// - `Ok(Some(format))`: the PNG holds exactly one source chunk. Pass `format` to
///   [`extract_bytes`]. The keywords are `mxfile` ([`Format::DrawioPng`]),
///   `application/vnd.excalidraw+json` in `tEXt` ([`Format::ExcalidrawPng`]) and `plantuml`
///   ([`Format::PlantUmlPng`]). [`extract_bytes`] with one of these formats on a PNG whose
///   source is another format reports [`ExtractionStatus::NoSource`].
/// - `Ok(None)`: a valid PNG with no source chunk. Other text chunks, such as `Software`,
///   do not count. `Ok(None)` is the `no-source` outcome of
///   `docs/contract/plugin-protocol.md`, section 5.5: the host decides from the file name
///   whether the run is incomplete. A `.drawio.png` or `.excalidraw.png` promises a source,
///   and a plain `.png` does not.
/// - `Err(ExtractionStatus::Malformed(_))`: the PNG breaks its format:
///   - no PNG signature, a bad CRC, a truncated chunk, or a chunk length over 2^31 - 1;
///   - a first chunk that is not `IHDR`, an `IHDR` that is not 13 bytes, or a second
///     `IHDR`;
///   - no `IDAT` before `IEND`, an `IDAT` after the run of `IDAT` chunks ended, an `IEND`
///     with data, or no `IEND`;
///   - a keyword that is empty or over 79 bytes, an unknown compression method or flag,
///     or an `iTXt` chunk cut inside its fields;
///   - two source chunks, with the same keyword or with different ones.
///
///   The file is not checked, whatever its name.
/// - `Err(ExtractionStatus::BudgetExhausted(_))`: more than 10,000 chunks (`png-chunks`) or a
///   text chunk over 16 MiB (`png-chunk`). The file is not checked, whatever its name.
///
/// # Errors
///
/// Returns the status that [`extract_bytes`] with [`Format::DrawioPng`],
/// [`Format::ExcalidrawPng`] or [`Format::PlantUmlPng`] reports for the same structural
/// failure.
pub fn sniff_png(bytes: &[u8]) -> Result<Option<Format>, ExtractionStatus> {
    png::walk(bytes).map(|source| source.map(|s| s.format))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_path_matches_extensions_case_insensitively() {
        for (path, want) in [
            ("flow.mmd", Some(Format::Mermaid)),
            ("dir/Flow.MMD", Some(Format::Mermaid)),
            ("x.mermaid", Some(Format::Mermaid)),
            ("mmd", None),
            (".mmd", None),
            ("dir.mmd/readme", None),
            ("flow.mmd.bak", None),
            ("seq.puml", Some(Format::PlantUml)),
            ("Seq.PlantUML", Some(Format::PlantUml)),
            ("board.excalidraw", Some(Format::Excalidraw)),
            ("a.drawio", Some(Format::Drawio)),
            ("a.dio", Some(Format::Drawio)),
            ("a.drawio.svg", Some(Format::DrawioSvg)),
            ("a.DRAWIO.png", Some(Format::DrawioPng)),
            ("board.Excalidraw.PNG", Some(Format::ExcalidrawPng)),
            ("dir.excalidraw.png/readme", None),
            ("plain.svg", None),
            ("plain.png", None),
            ("dir.drawio.svg/readme", None),
            ("notes.md", None),
            ("", None),
        ] {
            assert_eq!(Format::from_path(path), want, "{path:?}");
        }
    }

    #[test]
    fn from_lang_is_case_insensitive() {
        assert_eq!(Format::from_lang("Mermaid"), Some(Format::Mermaid));
        assert_eq!(Format::from_lang("rust"), None);
        assert_eq!(Format::from_lang("PlantUML"), Some(Format::PlantUml));
        assert_eq!(Format::from_lang(""), None);
    }

    #[test]
    fn lines_split_on_lf_crlf_and_lone_cr() {
        let got: Vec<_> = line_iter("a\nb\r\nc\rd")
            .map(|l| (l.start, l.text))
            .collect();
        assert_eq!(got, [(0, "a"), (2, "b"), (5, "c"), (7, "d")]);
        assert_eq!(line_iter("").count(), 0);
        assert_eq!(line_iter("a\n").count(), 1);
    }
}
