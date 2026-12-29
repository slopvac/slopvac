//! The hook wire types and the per-hook reply validators (plugin-protocol.md sections 5 and 8).
//!
//! A plugin result is never trusted. The host reads each result through the `parse_*`
//! functions here, and the driver of the Rust SDK runs the same `check_*` functions on a
//! handler's output before it sends it, so a plugin learns of a broken rule before the host
//! refuses it. Every error is a typed [`ReplyError`]; the host renders it through its message
//! registry and the driver names its [`OutputRule`](crate::OutputRule).
//!
//! With the `schema` feature the wire types derive [`schemars::JsonSchema`]. The host's
//! protocol schema is generated from them.

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use unicode_normalization::UnicodeNormalization as _;

use crate::limits::{MAX_EDITS_PER_DOCUMENT, MAX_INSERTED_BYTES};
use crate::reply::{ReplyError, Span, WireError, is_kebab, match_entries, parse_error_object};

#[cfg(feature = "schema")]
use crate::schema::{absent_not_null, bare_entry, bare_fields, text};

/// The pattern that the schema publishes for the `path` of a document and of a recipe file:
/// relative, with no drive letter, no backslash and no `..` segment. The text is the published
/// string, byte for byte. The checks of [`check_relative_path`] are stricter, and the host
/// applies them to every path. No reader here compiles this pattern.
pub const RELATIVE_PATH_PATTERN: &str =
    r"^(?!/)(?![A-Za-z]:)(?!.*\\)(?!(.*/)?\.\.(/|(?![\s\S]))).+(?![\s\S])";

/// One document sent to a hook.
///
/// Fields sit in alphabetical order, the order of the wire bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(
        rename = "PluginDocument",
        description = text::PLUGIN_DOCUMENT,
        transform = bare_fields
    )
)]
pub struct Document {
    /// Id unique inside the request.
    #[cfg_attr(feature = "schema", schemars(length(min = 1)))]
    pub id: String,
    /// Media type, when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(transform = absent_not_null))]
    pub media_type: Option<String>,
    /// Relative path. Sent only when `document-path` is granted.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "schema",
        schemars(
            transform = absent_not_null,
            extend("pattern" = RELATIVE_PATH_PATTERN)
        )
    )]
    pub path: Option<String>,
    /// UTF-8 text.
    pub text: String,
}

/// A finding sent to a fixer or scorer.
///
/// Fields sit in alphabetical order, the order of the wire bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(
        rename = "PluginFinding",
        description = text::PLUGIN_FINDING,
        transform = bare_fields
    )
)]
pub struct Finding {
    /// Message text.
    pub message: String,
    /// Qualified rule id.
    #[cfg_attr(feature = "schema", schemars(with = "crate::schema::RuleId"))]
    pub rule: String,
    /// `error`, `warning` or `suggestion`.
    #[cfg_attr(feature = "schema", schemars(with = "crate::schema::Severity"))]
    pub severity: String,
    /// Where the finding sits.
    #[cfg_attr(feature = "schema", schemars(with = "crate::schema::WireSpan"))]
    pub span: Span,
}

/// A document with the findings a fixer or scorer sees.
///
/// `findings` is declared first so that, with the flattened document, the keys keep
/// alphabetical order, the order of the wire bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct FindingsDocument {
    /// The selected findings.
    pub findings: Vec<Finding>,
    /// The document.
    #[serde(flatten)]
    pub document: Document,
}

/// A context tag from a tagger.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(description = text::TAG, transform = bare_fields)
)]
pub struct Tag {
    /// Context tag name.
    #[cfg_attr(feature = "schema", schemars(with = "crate::schema::ContextTag"))]
    pub kind: String,
    /// Where it applies.
    #[cfg_attr(feature = "schema", schemars(with = "crate::schema::WireSpan"))]
    pub span: Span,
    /// 0 to 1.
    #[cfg_attr(feature = "schema", schemars(extend("minimum" = 0, "maximum" = 1)))]
    pub confidence: f64,
    /// Why the tagger thinks so.
    pub evidence: String,
}

/// A prose segment from an extractor.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(description = text::SEGMENT, transform = bare_fields)
)]
pub struct Segment {
    /// Source span.
    #[cfg_attr(feature = "schema", schemars(with = "crate::schema::WireSpan"))]
    pub span: Span,
    /// Context of the segment.
    #[cfg_attr(feature = "schema", schemars(with = "crate::schema::ContextTag"))]
    pub context: String,
    /// Converted text when it differs from the source.
    #[serde(default, deserialize_with = "present_string")]
    #[cfg_attr(feature = "schema", schemars(transform = absent_not_null))]
    pub text: Option<String>,
}

/// An optional string field: absent is `None`, but a present `null` is an error.
fn present_string<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}

/// An edit from a fixer.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(description = text::FIX_EDIT, transform = bare_fields)
)]
pub struct FixEdit {
    /// Index into the findings sent for the document.
    pub finding: u64,
    /// Replaced range.
    #[cfg_attr(feature = "schema", schemars(with = "crate::schema::WireSpan"))]
    pub span: Span,
    /// Replacement text.
    pub text: String,
}

/// What a recipe wants done to a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "schema", schemars(inline, transform = bare_entry))]
pub enum RecipeAction {
    /// Create or replace.
    Write,
    /// Merge into an existing file.
    Merge,
    /// Delete.
    Remove,
}

/// One file in a recipe plan.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(
        description = text::RECIPE_FILE,
        transform = bare_fields,
        extend(
            "if" = {"properties": {"action": {"enum": ["write", "merge"]}}},
            "then" = {"required": ["content"]}
        )
    )
)]
pub struct RecipeFile {
    /// Path relative to the project root.
    #[cfg_attr(feature = "schema", schemars(extend("pattern" = RELATIVE_PATH_PATTERN)))]
    pub path: String,
    /// What to do.
    pub action: RecipeAction,
    /// New content for write and merge.
    #[serde(default, deserialize_with = "present_string")]
    #[cfg_attr(feature = "schema", schemars(transform = absent_not_null))]
    pub content: Option<String>,
}

/// A rendered report.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(
        rename = "RenderResult",
        description = text::RENDER_RESULT,
        transform = bare_fields
    )
)]
pub struct Rendered {
    /// The text. Callers sanitise it before a terminal write.
    pub output: String,
    /// Its media type.
    pub media_type: String,
}

/// One provider answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    /// Echoed item id.
    pub item: String,
    /// Model output. Untrusted.
    pub text: String,
    /// Model name the provider reports.
    pub model: String,
}

/// The review task of `provider/complete`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
#[cfg_attr(feature = "schema", schemars(inline, rename_all = "kebab-case"))]
#[non_exhaustive]
pub enum ProviderTask {
    /// Check the changed claims.
    FactCheck,
    /// Review the changed passages.
    Update,
    /// Review the whole document.
    Rewrite,
}

impl ProviderTask {
    /// The task as the protocol names it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::FactCheck => "fact-check",
            Self::Update => "update",
            Self::Rewrite => "rewrite",
        }
    }
}

/// What a `provider/complete` call sends, apart from the hook id that the handshake picks: the
/// `task`, the `model` when one is set, and the `items`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(inline, deny_unknown_fields, transform = bare_fields)
)]
#[non_exhaustive]
pub struct CompleteRequest {
    /// The review task.
    pub task: ProviderTask,
    /// The reviewer model. A call needs one; a dry run without one leaves it out.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "schema",
        schemars(length(min = 1), transform = absent_not_null)
    )]
    pub model: Option<String>,
    /// The items, at least one.
    #[cfg_attr(feature = "schema", schemars(length(min = 1)))]
    pub items: Vec<CompleteItem>,
}

impl CompleteRequest {
    /// A request for `task` on `model` with `items`.
    #[must_use]
    pub fn new(task: ProviderTask, model: Option<String>, items: Vec<CompleteItem>) -> Self {
        Self { task, model, items }
    }
}

/// An item sent to a provider.
///
/// Fields sit in alphabetical order, the order of the wire bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(inline, transform = bare_entry))]
pub struct CompleteItem {
    /// Id unique inside the request.
    #[cfg_attr(feature = "schema", schemars(length(min = 1)))]
    pub id: String,
    /// Extra instruction.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(transform = absent_not_null))]
    pub instruction: Option<String>,
    /// Text to review.
    pub text: String,
}

// ---- the checks each output passes, shared by the host and the driver

/// Check one tag against the text of its document: a valid span, a kebab-case kind and a
/// confidence from 0 to 1.
///
/// # Errors
/// The first rule the tag breaks.
pub fn check_tag(text: &str, kind: &str, span: Span, confidence: f64) -> Result<(), ReplyError> {
    if !is_kebab(kind) {
        return Err(ReplyError::TagKind {
            kind: kind.to_owned(),
        });
    }
    if !span.fits(text) {
        return Err(ReplyError::TagSpan);
    }
    if !(0.0..=1.0).contains(&confidence) {
        return Err(ReplyError::TagConfidence);
    }
    Ok(())
}

/// Check one segment against the text of its document: a kebab-case context and a valid span.
///
/// # Errors
/// The first rule the segment breaks.
pub fn check_segment(text: &str, span: Span, context: &str) -> Result<(), ReplyError> {
    if !is_kebab(context) {
        return Err(ReplyError::SegmentContext);
    }
    if !span.fits(text) {
        return Err(ReplyError::SegmentSpan);
    }
    Ok(())
}

/// Check that the segment spans of one document, in the order sent, are in source order
/// without overlap. A segment may start where the one before it ends.
///
/// # Errors
/// [`ReplyError::SegmentSpan`] for a span before or across the one ahead of it.
pub fn check_segment_order(spans: impl IntoIterator<Item = Span>) -> Result<(), ReplyError> {
    let mut end = 0;
    for span in spans {
        if span.start < end {
            return Err(ReplyError::SegmentSpan);
        }
        end = span.end;
    }
    Ok(())
}

/// Check a score: a finite number of at least 0.
///
/// # Errors
/// [`ReplyError::ScoreNotNumber`] for a non-finite score, [`ReplyError::ScoreNegative`] for a
/// negative one.
pub fn check_score(score: f64) -> Result<(), ReplyError> {
    if !score.is_finite() {
        Err(ReplyError::ScoreNotNumber)
    } else if score < 0.0 {
        Err(ReplyError::ScoreNegative)
    } else {
        Ok(())
    }
}

/// The parts of a fixer edit that [`check_edits`] reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct EditShape {
    /// The index of the finding the edit names.
    pub finding: u64,
    /// The replaced range.
    pub span: Span,
    /// The bytes of the replacement text.
    pub inserted: usize,
}

impl EditShape {
    /// The shape of an edit for `finding` over `span` that inserts `inserted` bytes.
    #[must_use]
    pub const fn new(finding: u64, span: Span, inserted: usize) -> Self {
        Self {
            finding,
            span,
            inserted,
        }
    }
}

impl From<&FixEdit> for EditShape {
    fn from(e: &FixEdit) -> Self {
        Self::new(e.finding, e.span, e.text.len())
    }
}

/// Check the edits of one document against its text and the spans of the findings sent for
/// it (section 5.2 and TM-14).
///
/// Every edit must name a sent finding and lie inside that finding's span, endpoints included.
/// Edits must not overlap; zero-width inserts at one offset do not. At most
/// [`MAX_EDITS_PER_DOCUMENT`] edits, and the inserted bytes stay within the lesser of
/// [`MAX_INSERTED_BYTES`] and four times the finding spans plus 4 KiB.
///
/// # Errors
/// The first rule the edits break.
pub fn check_edits(text: &str, findings: &[Span], edits: &[EditShape]) -> Result<(), ReplyError> {
    check_edits_placed(text, findings, edits).map_err(|e| e.unplaced().clone())
}

/// [`check_edits`], with each refusal placed below `/edits` in the entry.
fn check_edits_placed(
    text: &str,
    findings: &[Span],
    edits: &[EditShape],
) -> Result<(), ReplyError> {
    check_edit_count(edits.len()).map_err(|e| e.at("/edits"))?;
    for (i, e) in edits.iter().enumerate() {
        let at = |field: &str| format!("/edits/{i}{field}");
        let idx = usize::try_from(e.finding)
            .ok()
            .filter(|&i| i < findings.len());
        let Some(idx) = idx else {
            return Err(ReplyError::EditMissingFinding { finding: e.finding }.at(at("/finding")));
        };
        if !e.span.fits(text) {
            return Err(ReplyError::EditSpan.at(at("/span")));
        }
        if !findings[idx].contains(&e.span) {
            return Err(ReplyError::EditOutsideFinding { index: idx }.at(at("/span")));
        }
    }
    let mut order: Vec<Span> = edits.iter().map(|e| e.span).collect();
    order.sort_by_key(|s| (s.start, s.end));
    if order.windows(2).any(|pair| pair[0].end > pair[1].start) {
        return Err(ReplyError::EditsOverlap.at("/edits"));
    }
    let span_bytes: u64 = findings.iter().map(|f| f.end.saturating_sub(f.start)).sum();
    let cap = usize::try_from(span_bytes)
        .unwrap_or(usize::MAX)
        .saturating_mul(4)
        .saturating_add(4096)
        .min(MAX_INSERTED_BYTES);
    let inserted = edits
        .iter()
        .fold(0usize, |n, e| n.saturating_add(e.inserted));
    if inserted > cap {
        return Err(ReplyError::InsertedExceed { inserted, cap }.at("/edits"));
    }
    Ok(())
}

fn check_edit_count(count: usize) -> Result<(), ReplyError> {
    if count > MAX_EDITS_PER_DOCUMENT {
        return Err(ReplyError::EditsExceed {
            count,
            max: MAX_EDITS_PER_DOCUMENT,
        });
    }
    Ok(())
}

/// Why a relative path is refused (plugin-protocol.md section 8.2).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum PathError {
    /// The path is empty.
    #[error("empty path")]
    Empty,
    /// The path is longer than 1024 bytes.
    #[error("path too long")]
    TooLong,
    /// The path starts with `/` or holds a backslash.
    #[error("absolute path or backslash")]
    Absolute,
    /// The path holds a control character.
    #[error("control character")]
    Control,
    /// The path starts with a drive letter.
    #[error("drive letter")]
    Drive,
    /// The path holds a character Windows reserves.
    #[error("reserved character")]
    ReservedChar {
        /// The character.
        character: char,
    },
    /// The path has more than 32 segments.
    #[error("too many segments")]
    Segments,
    /// A segment is empty, `.` or `..`.
    #[error("segment not normal")]
    SegmentNotNormal {
        /// The segment.
        segment: String,
    },
    /// A segment ends with a dot or a space.
    #[error("segment ends with a dot or a space")]
    SegmentDotSpace,
    /// A segment is a Windows device name.
    #[error("reserved device name")]
    ReservedName {
        /// The segment.
        segment: String,
    },
}

const WINDOWS_RESERVED: [&str; 28] = [
    "con",
    "prn",
    "aux",
    "nul",
    "com1",
    "com2",
    "com3",
    "com4",
    "com5",
    "com6",
    "com7",
    "com8",
    "com9",
    "lpt1",
    "lpt2",
    "lpt3",
    "lpt4",
    "lpt5",
    "lpt6",
    "lpt7",
    "lpt8",
    "lpt9",
    // Superscript digits are device names too (U+00B9, U+00B2, U+00B3).
    "com\u{b9}",
    "com\u{b2}",
    "com\u{b3}",
    "lpt\u{b9}",
    "lpt\u{b2}",
    "lpt\u{b3}",
];

/// Check a path as text: relative, normal segments, no Windows tricks.
///
/// # Errors
/// The reason the path is refused.
pub fn check_relative_path(p: &str) -> Result<(), PathError> {
    if p.is_empty() {
        return Err(PathError::Empty);
    }
    if p.len() > 1024 {
        return Err(PathError::TooLong);
    }
    if p.starts_with('/') || p.contains('\\') {
        return Err(PathError::Absolute);
    }
    if p.chars().any(char::is_control) {
        return Err(PathError::Control);
    }
    let bytes = p.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(PathError::Drive);
    }
    if let Some(character) = p
        .chars()
        .find(|c| matches!(c, ':' | '<' | '>' | '"' | '|' | '?' | '*'))
    {
        return Err(PathError::ReservedChar { character });
    }
    let segments: Vec<&str> = p.split('/').collect();
    if segments.len() > 32 {
        return Err(PathError::Segments);
    }
    for seg in segments {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(PathError::SegmentNotNormal {
                segment: seg.to_owned(),
            });
        }
        if seg.ends_with('.') || seg.ends_with(' ') {
            return Err(PathError::SegmentDotSpace);
        }
        let stem = seg.split('.').next().unwrap_or(seg).to_ascii_lowercase();
        if WINDOWS_RESERVED.contains(&stem.as_str()) {
            return Err(PathError::ReservedName {
                segment: seg.to_owned(),
            });
        }
    }
    Ok(())
}

/// Keys under which two names count as the same file. Names collide when any
/// key matches; the prefixes keep the two key spaces apart. The sensitive-path
/// deny list classifies from these same keys.
///
/// Both keys first drop every `Default_Ignorable_Code_Point` (zero-width
/// space, soft hyphen, the joiners, variation selectors and so on). ext4
/// casefold strips them before it folds, so `.slopvac` and `.slop\u{200B}vac`
/// name the same file there. The HFS+ comparison table skips some of them, such
/// as U+200C and U+FEFF, so `.slop\u{200C}vac` is the same file there too.
///
/// The canonical key is the caseless match of Unicode 3.13 (D145):
/// `NFD(toCasefold(NFD(x)))`. The case fold is the full, table-backed
/// `CaseFolding.txt` fold from the `caseless` crate, so `ς` and `Σ` meet at `σ`
/// and both `ß` and `ẞ` become `ss`, with none of the context rules of
/// `str::to_lowercase`.
///
/// That fold is not a superset of file system equivalence. NTFS compares names
/// by an uppercase table, which merges `I` with the dotless `ı` (U+0131) where
/// default folding keeps them apart. The second key models it: NFC, then simple
/// per-character uppercasing, keeping a character whose uppercase is more than
/// one character. The keys can merge more names than a given file system does,
/// which only refuses more paths; plugin and recipe paths are not limited to ASCII, so
/// refusing non-ASCII names was not an option.
#[must_use]
pub fn collision_keys(path: &str) -> [String; 2] {
    static IGNORABLE: LazyLock<Regex> = LazyLock::new(|| {
        #[expect(
            clippy::expect_used,
            reason = "a constant pattern that always compiles"
        )]
        Regex::new(r"\p{Default_Ignorable_Code_Point}").expect("a valid constant pattern")
    });
    let path = IGNORABLE.replace_all(path, "");
    let decomposed: String = path.nfd().collect();
    let canonical: String = caseless::default_case_fold_str(&decomposed).nfd().collect();
    let upper: String = path
        .nfc()
        .map(|c| {
            let mut up = c.to_uppercase();
            match (up.next(), up.next()) {
                (Some(u), None) => u,
                _ => c,
            }
        })
        .collect();
    [format!("c:{canonical}"), format!("n:{upper}")]
}

/// The paths of one recipe plan, checked one file at a time in plan order.
#[derive(Debug, Default)]
pub struct RecipePaths {
    seen: HashSet<String>,
}

impl RecipePaths {
    /// An empty plan.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Check the next file of the plan: its path passes [`check_relative_path`], a write or a
    /// merge has content, and no earlier path of the plan shares a [`collision_keys`] key.
    ///
    /// The collision check is deliberately on the raw path: it runs before any file system
    /// access, so two paths folding to one key are refused even if a symlink would send them
    /// to different targets. Applying a plan still checks the resolved targets.
    ///
    /// # Errors
    /// The first rule the file breaks.
    pub fn check(
        &mut self,
        path: &str,
        action: RecipeAction,
        has_content: bool,
    ) -> Result<(), ReplyError> {
        check_relative_path(path).map_err(|reason| ReplyError::RecipePath {
            path: path.to_owned(),
            reason,
        })?;
        if matches!(action, RecipeAction::Write | RecipeAction::Merge) && !has_content {
            return Err(ReplyError::RecipeNoContent {
                path: path.to_owned(),
            });
        }
        let keys = collision_keys(path);
        if keys.iter().any(|k| self.seen.contains(k)) {
            return Err(ReplyError::RecipePathTwice {
                path: path.to_owned(),
            });
        }
        self.seen.extend(keys);
        Ok(())
    }
}

/// Check a provider's answer for one item: a non-empty model name.
///
/// # Errors
/// [`ReplyError::ProviderEntry`] for an empty model.
pub fn check_model(model: &str) -> Result<(), ReplyError> {
    if model.is_empty() {
        return Err(ReplyError::ProviderEntry);
    }
    Ok(())
}

/// Why [`resolve_in_root`] refuses a path.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ResolveError {
    /// The path breaks a rule of [`check_relative_path`].
    #[error(transparent)]
    Path(PathError),
    /// The project root cannot be made canonical.
    #[error("project root: {0}")]
    ProjectRoot(std::io::Error),
    /// A symlink on the way cannot be resolved.
    #[error("symlink {path}: {error}")]
    Symlink {
        /// The symlink.
        path: PathBuf,
        /// The OS error.
        error: std::io::Error,
    },
    /// A symlink on the way resolves outside the root.
    #[error("{path} leaves the project root")]
    LeavesRoot {
        /// The relative path as given.
        path: String,
    },
    /// A component on the way cannot be checked.
    #[error("{path}: {error}")]
    Io {
        /// The component.
        path: PathBuf,
        /// The OS error.
        error: std::io::Error,
    },
}

/// Resolve a relative path under `root`, refusing any route that leaves it.
///
/// Every existing component is checked: a symlink must resolve inside the canonical root. This
/// is a check at one moment. Applying a plan needs the no-follow writes of the threat model
/// (O6).
///
/// # Errors
/// The [`ResolveError`] that refuses the path.
pub fn resolve_in_root(root: &Path, rel: &str) -> Result<PathBuf, ResolveError> {
    check_relative_path(rel).map_err(ResolveError::Path)?;
    let root = root.canonicalize().map_err(ResolveError::ProjectRoot)?;
    let mut cur = root.clone();
    let mut rest = rel.split('/');
    for seg in rest.by_ref() {
        cur.push(seg);
        match std::fs::symlink_metadata(&cur) {
            Ok(m) if m.file_type().is_symlink() => {
                let resolved = cur.canonicalize().map_err(|error| ResolveError::Symlink {
                    path: cur.clone(),
                    error,
                })?;
                if !resolved.starts_with(&root) {
                    return Err(ResolveError::LeavesRoot {
                        path: rel.to_owned(),
                    });
                }
                cur = resolved;
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                cur.extend(rest);
                break;
            }
            Err(error) => return Err(ResolveError::Io { path: cur, error }),
        }
    }
    Ok(cur)
}

/// The path a plugin sees for a document (section 8.1).
///
/// `None` is standard input and gives `<stdin>`. A path under `root` becomes root-relative with
/// `/` separators. Any other path becomes `<external>/<file name>`.
#[must_use]
pub fn plugin_path(root: &Path, path: Option<&Path>) -> String {
    let Some(path) = path else {
        return "<stdin>".to_owned();
    };
    if let Ok(rel) = path.strip_prefix(root) {
        let parts: Vec<String> = rel
            .components()
            .filter_map(|c| match c {
                Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect();
        if !parts.is_empty() && !rel.components().any(|c| matches!(c, Component::ParentDir)) {
            return parts.join("/");
        }
    }
    let name = path
        .file_name()
        .map_or_else(|| "file".to_owned(), |n| n.to_string_lossy().into_owned());
    format!("<external>/{name}")
}

// ---- the readers of each result, which run the checks above

/// Decode `v` as `T` through [`crate::from_value`], so a struct given as an array is refused.
///
/// # Errors
/// [`ReplyError::ParseFailed`] naming `what`.
pub fn from<T: for<'de> Deserialize<'de>>(v: &Value, what: &str) -> Result<T, ReplyError> {
    crate::typed::from_value_at::<T>(v).map_err(|e| {
        ReplyError::ParseFailed {
            what: what.to_owned(),
            error: e.error.to_string(),
        }
        .at(e.pointer)
    })
}

fn array_of<'a>(entry: &'a Value, field: &str) -> Result<&'a [Value], ReplyError> {
    match entry.get(field) {
        None => Ok(&[]),
        Some(Value::Array(a)) => Ok(a),
        Some(_) => Err(ReplyError::FieldNotArray {
            field: field.to_owned(),
        }
        .at(format!("/{field}"))),
    }
}

/// How many tags one document entry holds, read before any of them is parsed.
///
/// # Errors
/// [`ReplyError::FieldNotArray`] when `tags` is present and not an array.
pub fn tag_count(entry: &Value) -> Result<usize, ReplyError> {
    array_of(entry, "tags").map(<[Value]>::len)
}

/// Parse and check the tags of one document entry.
///
/// # Errors
/// The first rule a tag breaks.
pub fn parse_tags(entry: &Value, text: &str) -> Result<Vec<Tag>, ReplyError> {
    (0..)
        .zip(array_of(entry, "tags")?)
        .map(|(i, v)| {
            let at = format!("/tags/{i}");
            let tag: Tag = from(v, "tag").map_err(|e| e.under(&at))?;
            check_tag(text, &tag.kind, tag.span, tag.confidence).map_err(|e| {
                let field = match e {
                    ReplyError::TagKind { .. } => "kind",
                    ReplyError::TagSpan => "span",
                    _ => "confidence",
                };
                e.at(format!("{at}/{field}"))
            })?;
            Ok(tag)
        })
        .collect()
}

/// Parse and check the segments of one document entry.
///
/// # Errors
/// The first rule a segment breaks.
pub fn parse_segments(entry: &Value, text: &str) -> Result<Vec<Segment>, ReplyError> {
    let segments: Vec<Segment> = (0..)
        .zip(array_of(entry, "segments")?)
        .map(|(i, v)| {
            let at = format!("/segments/{i}");
            let seg: Segment = from(v, "segment").map_err(|e| e.under(&at))?;
            check_segment(text, seg.span, &seg.context).map_err(|e| {
                let field = match e {
                    ReplyError::SegmentContext => "context",
                    _ => "span",
                };
                e.at(format!("{at}/{field}"))
            })?;
            Ok(seg)
        })
        .collect::<Result<_, ReplyError>>()?;
    check_segment_order(segments.iter().map(|s| s.span)).map_err(|e| {
        // The first segment that starts before the end of the one ahead of it.
        let i = segments
            .windows(2)
            .position(|w| w[1].span.start < w[0].span.end)
            .map_or(0, |i| i + 1);
        e.at(format!("/segments/{i}/span"))
    })?;
    Ok(segments)
}

/// Parse a score entry. A missing score is `None`.
///
/// # Errors
/// [`ReplyError::ScoreNotNumber`] or [`ReplyError::ScoreNegative`].
pub fn parse_score(entry: &Value) -> Result<Option<f64>, ReplyError> {
    match entry.get("score") {
        None => Ok(None),
        Some(v) => {
            let s = v
                .as_f64()
                .ok_or_else(|| ReplyError::ScoreNotNumber.at("/score"))?;
            if s.is_finite() && s >= 0.0 {
                Ok(Some(s))
            } else {
                Err(ReplyError::ScoreNegative.at("/score"))
            }
        }
    }
}

/// Parse and check the edits of one fixer entry against the sent document and findings, with
/// the rules of [`check_edits`]. Any violation rejects every edit of the document.
///
/// # Errors
/// The first rule the edits break.
pub fn parse_edits(
    entry: &Value,
    text: &str,
    findings: &[Finding],
) -> Result<Vec<FixEdit>, ReplyError> {
    let raw = array_of(entry, "edits")?;
    check_edit_count(raw.len()).map_err(|e| e.at("/edits"))?;
    let edits: Vec<FixEdit> = (0..)
        .zip(raw)
        .map(|(i, v)| from(v, "edit").map_err(|e| e.under(&format!("/edits/{i}"))))
        .collect::<Result<_, _>>()?;
    let spans: Vec<Span> = findings.iter().map(|f| f.span).collect();
    let shapes: Vec<EditShape> = edits.iter().map(EditShape::from).collect();
    check_edits_placed(text, &spans, &shapes)?;
    Ok(edits)
}

/// Parse the result of a renderer.
///
/// # Errors
/// [`ReplyError::ParseFailed`] when `output` or `media_type` is missing.
pub fn parse_rendered(result: &Value) -> Result<Rendered, ReplyError> {
    from(result, "render result")
}

/// Which stage refused a provider result.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum CompletionsError {
    /// The result breaks section 5.3: no `results` list, an entry without an `item` string,
    /// an item that is missing, not requested or repeated, or an entry without `error` that
    /// lacks `text` or a non-empty `model`.
    #[error(transparent)]
    Refused(ReplyError),
    /// An entry's error object is itself malformed.
    #[error(transparent)]
    ErrorObject(ReplyError),
}

/// Check the result of a provider against the sent item ids. The entries come back in the
/// order of `sent`, whatever order the plugin used.
///
/// # Errors
/// The [`CompletionsError`] of the stage that refused the result.
pub fn parse_completions(
    result: &Value,
    sent: &[&str],
) -> Result<Vec<Result<Completion, WireError>>, CompletionsError> {
    let entries = match_entries(result, "item", sent).map_err(CompletionsError::Refused)?;
    entries
        .into_iter()
        .map(|e| {
            let place = entry_place(result, e);
            if let Some(err) = e.get("error") {
                return Ok(Err(parse_error_object(err).map_err(|x| {
                    CompletionsError::ErrorObject(x.under(&format!("{place}/error")))
                })?));
            }
            let text = e.get("text").and_then(Value::as_str);
            let model = e.get("model").and_then(Value::as_str);
            let (Some(text), Some(model)) = (text, model) else {
                return Err(CompletionsError::Refused(
                    ReplyError::ProviderEntry.at(place),
                ));
            };
            check_model(model).map_err(|x| CompletionsError::Refused(x.at(place)))?;
            let item = e.get("item").and_then(Value::as_str).unwrap_or_default();
            Ok(Ok(Completion {
                item: item.to_owned(),
                text: text.to_owned(),
                model: model.to_owned(),
            }))
        })
        .collect()
}

/// The place of `entry` in the `results` list of `result`: its index below `/results`, or `""`
/// when `entry` is not one of the values that [`match_entries`] returned for `result`.
fn entry_place(result: &Value, entry: &Value) -> String {
    result
        .get("results")
        .and_then(Value::as_array)
        .and_then(|all| all.iter().position(|e| std::ptr::eq(e, entry)))
        .map_or_else(String::new, |i| format!("/results/{i}"))
}

/// Parse and check a recipe plan with [`RecipePaths`].
///
/// # Errors
/// [`ReplyError::FilesMissing`], or the first rule a file breaks.
pub fn parse_recipe(result: &Value) -> Result<Vec<RecipeFile>, ReplyError> {
    let files = result
        .get("files")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            let place = if result.get("files").is_some() {
                "/files"
            } else {
                ""
            };
            ReplyError::FilesMissing.at(place)
        })?;
    let mut paths = RecipePaths::new();
    (0..)
        .zip(files)
        .map(|(i, v)| {
            let at = format!("/files/{i}");
            let f: RecipeFile = from(v, "recipe file").map_err(|e| e.under(&at))?;
            paths
                .check(&f.path, f.action, f.content.is_some())
                .map_err(|e| match e {
                    ReplyError::RecipeNoContent { .. } => e.at(at),
                    _ => e.at(format!("{at}/path")),
                })?;
            Ok(f)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use rstest::rstest;
    use serde_json::json;

    use super::*;

    /// A refusal without its place.
    fn bare<T>(r: Result<T, ReplyError>) -> Result<T, ReplyError> {
        r.map_err(|e| e.unplaced().clone())
    }

    fn bare_completions<T>(r: Result<T, CompletionsError>) -> Result<T, CompletionsError> {
        r.map_err(|e| match e {
            CompletionsError::Refused(e) => CompletionsError::Refused(e.unplaced().clone()),
            CompletionsError::ErrorObject(e) => CompletionsError::ErrorObject(e.unplaced().clone()),
        })
    }

    fn finding(start: u64, end: u64) -> Finding {
        Finding {
            rule: "core:x".into(),
            severity: "warning".into(),
            span: Span::new(start, end),
            message: "m".into(),
        }
    }

    fn tag(kind: &str, start: u64, end: u64, confidence: f64) -> Value {
        json!({"kind": kind, "span": {"start": start, "end": end}, "confidence": confidence, "evidence": "e"})
    }

    #[rstest]
    #[case(tag("Code", 0, 1, 1.0), ReplyError::TagKind { kind: "Code".into() })]
    #[case(tag("code", 0, 9, 1.0), ReplyError::TagSpan)]
    #[case(tag("code", 0, 1, 1.5), ReplyError::TagConfidence)]
    fn a_tag_names_the_rule_it_breaks(#[case] t: Value, #[case] want: ReplyError) {
        assert_eq!(bare(parse_tags(&json!({"tags": [t]}), "ab")), Err(want));
    }

    #[test]
    fn an_explicit_null_list_is_not_an_array_and_an_absent_one_is_empty() {
        assert_eq!(parse_tags(&json!({}), "ab"), Ok(vec![]));
        assert_eq!(
            bare(parse_tags(&json!({"tags": null}), "ab")),
            Err(ReplyError::FieldNotArray {
                field: "tags".into()
            })
        );
        assert!(matches!(
            bare(parse_tags(&json!({"tags": [{"kind": "k"}]}), "ab")),
            Err(ReplyError::ParseFailed { what, .. }) if what == "tag"
        ));
    }

    #[rstest]
    #[case(&[(0, 4), (4, 8)], Ok(()))]
    #[case(&[(2, 2), (2, 4)], Ok(()))]
    #[case(&[(0, 5), (4, 8)], Err(ReplyError::SegmentSpan))]
    #[case(&[(4, 8), (0, 4)], Err(ReplyError::SegmentSpan))]
    fn segments_keep_source_order(
        #[case] spans: &[(u64, u64)],
        #[case] want: Result<(), ReplyError>,
    ) {
        let list: Vec<Value> = spans
            .iter()
            .map(|(a, b)| json!({"span": {"start": a, "end": b}, "context": "prose"}))
            .collect();
        let got = bare(parse_segments(&json!({ "segments": list }), "abcdefgh")).map(|_| ());
        assert_eq!(got, want);
    }

    #[rstest]
    #[case(json!(1.5), Ok(Some(1.5)))]
    #[case(json!("1"), Err(ReplyError::ScoreNotNumber))]
    #[case(json!(-1), Err(ReplyError::ScoreNegative))]
    fn a_score_is_a_number_of_at_least_zero(
        #[case] score: Value,
        #[case] want: Result<Option<f64>, ReplyError>,
    ) {
        assert_eq!(bare(parse_score(&json!({ "score": score }))), want);
        assert_eq!(check_score(f64::NAN), Err(ReplyError::ScoreNotNumber));
    }

    fn edit(finding: i64, start: u64, end: u64, text: &str) -> Value {
        json!({"finding": finding, "span": {"start": start, "end": end}, "text": text})
    }

    #[rstest]
    #[case(vec![edit(1, 2, 3, "x")], ReplyError::EditMissingFinding { finding: 1 })]
    #[case(vec![edit(0, 2, 11, "x")], ReplyError::EditSpan)]
    #[case(vec![edit(0, 1, 3, "x")], ReplyError::EditOutsideFinding { index: 0 })]
    #[case(vec![edit(0, 2, 4, ""), edit(0, 3, 3, "")], ReplyError::EditsOverlap)]
    #[case(vec![edit(0, 2, 2, &"y".repeat(4113))], ReplyError::InsertedExceed { inserted: 4113, cap: 4112 })]
    fn an_edit_names_the_rule_it_breaks(#[case] edits: Vec<Value>, #[case] want: ReplyError) {
        let got = bare(parse_edits(
            &json!({ "edits": edits }),
            "0123456789",
            &[finding(2, 6)],
        ));
        assert_eq!(got, Err(want));
    }

    #[test]
    fn edits_inside_the_finding_including_its_endpoints_pass() {
        for (s, e) in [(2, 2), (6, 6), (2, 6), (3, 4)] {
            let v = json!({ "edits": [edit(0, s, e, "x")] });
            assert!(parse_edits(&v, "0123456789", &[finding(2, 6)]).is_ok());
        }
        let many = vec![EditShape::new(0, Span::new(0, 0), 0); MAX_EDITS_PER_DOCUMENT + 1];
        assert_eq!(
            check_edits("", &[Span::new(0, 0)], &many),
            Err(ReplyError::EditsExceed {
                count: MAX_EDITS_PER_DOCUMENT + 1,
                max: MAX_EDITS_PER_DOCUMENT
            })
        );
    }

    #[rstest]
    #[case("", PathError::Empty)]
    #[case("/etc/passwd", PathError::Absolute)]
    #[case("a\\b", PathError::Absolute)]
    #[case("a\tb", PathError::Control)]
    #[case("C:/x", PathError::Drive)]
    #[case("ab:c", PathError::ReservedChar { character: ':' })]
    #[case("a/../x", PathError::SegmentNotNormal { segment: "..".into() })]
    #[case("a//b", PathError::SegmentNotNormal { segment: String::new() })]
    #[case("trail.", PathError::SegmentDotSpace)]
    #[case("dir/NUL.txt", PathError::ReservedName { segment: "NUL.txt".into() })]
    #[case("com\u{b9}", PathError::ReservedName { segment: "com\u{b9}".into() })]
    fn a_relative_path_names_why_it_is_refused(#[case] path: &str, #[case] want: PathError) {
        assert_eq!(check_relative_path(path), Err(want));
    }

    #[test]
    fn long_and_deep_paths_are_refused_and_plain_ones_pass() {
        assert_eq!(
            check_relative_path(&"a".repeat(1025)),
            Err(PathError::TooLong)
        );
        assert_eq!(
            check_relative_path(&["a"; 33].join("/")),
            Err(PathError::Segments)
        );
        for good in ["AGENTS.md", ".claude/settings.json", "a/b/c.txt"] {
            assert_eq!(check_relative_path(good), Ok(()));
        }
    }

    #[rstest]
    #[case::ascii_case("a", "A")]
    #[case::sharp_s("stra\u{df}e", "STRASSE")]
    #[case::normalization("caf\u{e9}", "cafe\u{301}")]
    #[case::soft_hyphen("a\u{ad}b", "ab")]
    #[case::dotless_i("I", "\u{131}")]
    fn recipe_paths_that_fold_to_one_key_are_refused(#[case] a: &str, #[case] b: &str) {
        let plan = json!({"files": [
            {"path": a, "action": "remove"},
            {"path": b, "action": "remove"},
        ]});
        assert_eq!(
            bare(parse_recipe(&plan)),
            Err(ReplyError::RecipePathTwice { path: b.into() })
        );
    }

    #[test]
    fn a_recipe_file_needs_a_good_path_and_content_for_a_write() {
        let plan = |file: Value| bare(parse_recipe(&json!({ "files": [file] })));
        assert_eq!(
            plan(json!({"path": "a", "action": "write"})),
            Err(ReplyError::RecipeNoContent { path: "a".into() })
        );
        assert_eq!(
            plan(json!({"path": "con", "action": "remove"})),
            Err(ReplyError::RecipePath {
                path: "con".into(),
                reason: PathError::ReservedName {
                    segment: "con".into()
                }
            })
        );
        assert_eq!(
            bare(parse_recipe(&json!({}))),
            Err(ReplyError::FilesMissing)
        );
        assert_eq!(
            plan(json!({"path": "a", "action": "remove"})).map(|f| f.len()),
            Ok(1)
        );
    }

    #[test]
    fn a_provider_result_names_the_stage_that_refused_it() {
        let sent = ["i1", "i2"];
        let ok = |i: &str| json!({"item": i, "text": "t", "model": "m"});
        let no_model = json!({"results": [ok("i1"), {"item": "i2", "text": "t", "model": ""}]});
        assert_eq!(
            bare_completions(parse_completions(&no_model, &sent)),
            Err(CompletionsError::Refused(ReplyError::ProviderEntry))
        );
        let bad_error = json!({"results": [ok("i1"), {"item": "i2", "error": {"message": "m"}}]});
        assert_eq!(
            bare_completions(parse_completions(&bad_error, &sent)),
            Err(CompletionsError::ErrorObject(ReplyError::ErrorCodeMissing))
        );
        let out = parse_completions(&json!({"results": [ok("i2"), ok("i1")]}), &sent).unwrap();
        assert_eq!(out[0].as_ref().map(|c| c.item.as_str()), Ok("i1"));
    }

    #[test]
    fn every_hook_rule_maps_to_its_output_rule() {
        use crate::OutputRule;
        let cases = [
            (ReplyError::TagSpan, OutputRule::TagSpan),
            (ReplyError::SegmentSpan, OutputRule::SegmentSpan),
            (ReplyError::EditsOverlap, OutputRule::EditsOverlap),
            (ReplyError::ProviderEntry, OutputRule::ProviderEntry),
            (
                ReplyError::RecipePathTwice { path: "a".into() },
                OutputRule::RecipePathTwice,
            ),
            (ReplyError::ResultsMissing, OutputRule::Other),
        ];
        for (e, want) in cases {
            assert_eq!(e.rule(), want, "{e:?}");
        }
    }

    /// A refusal names the value it refused, relative to the entry or the result it read.
    #[rstest]
    #[case::tag_kind(parse_tags(&json!({"tags": [tag("Code", 0, 1, 1.0)]}), "ab"), "/tags/0/kind")]
    #[case::tag_span(parse_tags(&json!({"tags": [tag("a", 0, 1, 1.0), tag("a", 0, 9, 1.0)]}), "ab"), "/tags/1/span")]
    #[case::tag_list(parse_tags(&json!({"tags": {}}), "ab"), "/tags")]
    #[case::segment_order(parse_segments(&json!({"segments": [
        {"span": {"start": 0, "end": 5}, "context": "a"},
        {"span": {"start": 4, "end": 6}, "context": "a"}]}), "abcdefgh"), "/segments/1/span")]
    #[case::score(parse_score(&json!({"score": -1})), "/score")]
    #[case::edit_finding(parse_edits(&json!({"edits": [edit(3, 2, 3, "x")]}), "0123456789", &[finding(2, 6)]), "/edits/0/finding")]
    #[case::edit_overlap(parse_edits(&json!({"edits": [edit(0, 2, 4, ""), edit(0, 3, 3, "")]}), "0123456789", &[finding(2, 6)]), "/edits")]
    #[case::recipe_path(parse_recipe(&json!({"files": [{"path": "a", "action": "remove"}, {"path": "A", "action": "remove"}]})), "/files/1/path")]
    #[case::recipe_files(parse_recipe(&json!({"files": 1})), "/files")]
    fn a_refusal_names_its_place<T: std::fmt::Debug>(
        #[case] got: Result<T, ReplyError>,
        #[case] pointer: &str,
    ) {
        assert_eq!(got.unwrap_err().pointer(), pointer);
    }

    #[test]
    fn a_provider_refusal_names_its_entry() {
        let result = json!({"results": [
            {"item": "i1", "text": "t", "model": "m"},
            {"item": "i2", "text": "t", "model": ""},
        ]});
        let Err(CompletionsError::Refused(e)) = parse_completions(&result, &["i1", "i2"]) else {
            panic!("expected a refusal");
        };
        assert_eq!(e.pointer(), "/results/1");
    }
}
