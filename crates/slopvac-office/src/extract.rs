//! The extraction entry point: a format id and the container bytes in, a contract reply out.
//!
//! [`Output`] collects the segments and skipped entries and charges the output budgets of
//! plugin-protocol.md section 5.5.5 before each allocation: the segment count (skipped
//! entries included), the text bytes, and the part and locator lengths. A breach is a
//! budget failure, never a cut result.

use slopvac_extract::{
    BinaryFormat, BudgetName, ByteSpan, Deadline, DeclineReason, EXTRACT_DEADLINE, Extraction,
    Failure, MAX_ESCAPED_LOCATOR_CHARS, MAX_LOCATOR_CHARS, MAX_PART_CHARS, MAX_SEGMENTS,
    MAX_TEXT_BYTES, OriginKind, ReadOutcome, Reply, Segment, SystemClock, Unsupported, escaped_len,
};

use crate::error::ReadError;
use crate::limits::Limits;
use crate::odf;
use crate::ooxml::{docx, pptx, xlsx};

/// The context tag of every segment: Office text is prose.
const CONTEXT: &str = "prose";

/// The longest media type a skipped entry reports, in bytes: two names of 127 characters
/// and the slash between them, the longest type RFC 6838 section 4.2 allows. The package
/// states its own content types, and one `Default` may name thousands of entries, so a
/// longer type is left out of the report rather than copied into each entry.
const MAX_MEDIA_TYPE_BYTES: usize = 255;

impl From<ReadError> for Failure {
    /// A reader refusal as the contract outcome: a budget keeps its `data.budget` name and
    /// limit, an encrypted entry is `binary-encrypted`, and every other refusal is
    /// `extract-malformed`.
    fn from(error: ReadError) -> Self {
        match error {
            ReadError::Budget { budget, limit } => Self::Budget {
                budget: BudgetName::parse(budget.name()),
                limit,
            },
            ReadError::Encrypted => Self::Encrypted,
            _ => Self::Malformed,
        }
    }
}

/// Every format [`extract`] reads: the Office Open XML formats and odt, odp and ods. Each
/// other format is declined with `unknown-format`.
pub const FORMATS: &[BinaryFormat] = &[
    BinaryFormat::Docx,
    BinaryFormat::Docm,
    BinaryFormat::Dotx,
    BinaryFormat::Dotm,
    BinaryFormat::Pptx,
    BinaryFormat::Pptm,
    BinaryFormat::Ppsx,
    BinaryFormat::Ppsm,
    BinaryFormat::Potx,
    BinaryFormat::Potm,
    BinaryFormat::Xlsx,
    BinaryFormat::Xlsm,
    BinaryFormat::Xltx,
    BinaryFormat::Xltm,
    BinaryFormat::Odt,
    BinaryFormat::Odp,
    BinaryFormat::Ods,
];

/// Extract the prose of a container of `format` under the contract limits.
///
/// This crate reads docx, docm, dotx and dotm, pptx, pptm, ppsx, ppsm, potx and potm, xlsx,
/// xlsm, xltx and xltm, and the `OpenDocument` formats odt, odp and ods, each with its
/// template form. [`FORMATS`] lists them. It declines every other format with
/// `unknown-format`.
///
/// The read runs under a deadline of [`EXTRACT_DEADLINE`] on the system clock, checked
/// before each entry; a passed deadline fails the document with the `deadline` budget.
#[must_use]
pub fn extract(format: BinaryFormat, bytes: &[u8]) -> Reply {
    extract_until(
        format,
        bytes,
        Deadline::start(&SystemClock, EXTRACT_DEADLINE),
    )
}

/// Extract like [`extract`], under `deadline` instead of one started on the system clock.
#[must_use]
pub fn extract_until(format: BinaryFormat, bytes: &[u8], deadline: Deadline) -> Reply {
    let limits = Limits {
        deadline: Some(deadline),
        ..Limits::default()
    };
    extract_with(format, bytes, &limits)
}

/// Extract the prose of a container of `format` under the reader `limits`. The output
/// budgets are always the contract values.
#[must_use]
pub fn extract_with(format: BinaryFormat, bytes: &[u8], limits: &Limits) -> Reply {
    match run(format, bytes, limits, OutputLimits::CONTRACT) {
        Ok(extraction) => Reply::Read(extraction),
        Err(failure) => Reply::Failed(failure),
    }
}

pub(crate) fn run(
    format: BinaryFormat,
    bytes: &[u8],
    limits: &Limits,
    budget: OutputLimits,
) -> Result<Extraction, Failure> {
    let mut out = Output::new(budget);
    match format {
        BinaryFormat::Docx | BinaryFormat::Docm | BinaryFormat::Dotx | BinaryFormat::Dotm => {
            docx::read(format, bytes, limits, &mut out)?;
        }
        BinaryFormat::Pptx
        | BinaryFormat::Pptm
        | BinaryFormat::Ppsx
        | BinaryFormat::Ppsm
        | BinaryFormat::Potx
        | BinaryFormat::Potm => {
            pptx::read(format, bytes, limits, &mut out)?;
        }
        BinaryFormat::Xlsx | BinaryFormat::Xlsm | BinaryFormat::Xltx | BinaryFormat::Xltm => {
            xlsx::read(format, bytes, limits, &mut out)?;
        }
        BinaryFormat::Odt | BinaryFormat::Odp | BinaryFormat::Ods => {
            odf::read(format, bytes, limits, &mut out)?;
        }
        _ => return Err(Failure::Declined(DeclineReason::UnknownFormat)),
    }
    Ok(out.finish())
}

/// The output budgets one extraction runs under.
#[derive(Debug, Clone, Copy)]
pub(crate) struct OutputLimits {
    pub(crate) segments: u64,
    pub(crate) text_bytes: u64,
}

impl OutputLimits {
    /// The values of plugin-protocol.md section 5.5.5.
    pub(crate) const CONTRACT: Self = Self {
        segments: MAX_SEGMENTS,
        text_bytes: MAX_TEXT_BYTES,
    };
}

/// Widen a count. No supported target has a `usize` wider than 64 bits.
fn wide(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}

/// A character that section 5.5.3 forbids in a part or locator.
const fn forbidden(c: char) -> bool {
    matches!(
        c,
        '\u{0}'..='\u{1F}' | '\u{7F}'..='\u{9F}' | '\u{61C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

/// The segments and skipped entries of one extraction, charged as they arrive.
pub(crate) struct Output {
    limits: OutputLimits,
    segments: Vec<Segment>,
    unsupported: Vec<Unsupported>,
    text: u64,
}

impl Output {
    const fn new(limits: OutputLimits) -> Self {
        Self {
            limits,
            segments: Vec::new(),
            unsupported: Vec::new(),
            text: 0,
        }
    }

    /// Charge one more segment or skipped entry.
    fn charge_entry(&self) -> Result<(), Failure> {
        let count = wide(self.segments.len()).saturating_add(wide(self.unsupported.len()));
        if count >= self.limits.segments {
            return Err(Failure::Budget {
                budget: BudgetName::Segments,
                limit: self.limits.segments,
            });
        }
        Ok(())
    }

    /// Check that a segment text of `held` bytes may grow by `add` bytes.
    pub(crate) fn room(&self, held: usize, add: usize) -> Result<(), Failure> {
        if self
            .text
            .saturating_add(wide(held))
            .saturating_add(wide(add))
            > self.limits.text_bytes
        {
            return Err(Failure::Budget {
                budget: BudgetName::Text,
                limit: self.limits.text_bytes,
            });
        }
        Ok(())
    }

    /// Check that one more segment of `len` text bytes fits both budgets, before its text
    /// is built. A reader that copies one source text into many segments calls this first,
    /// so a breach allocates no copy.
    pub(crate) fn reserve(&self, len: usize) -> Result<(), Failure> {
        self.charge_entry()?;
        self.room(0, len)
    }

    /// The number of segments given so far, which is the index of the next one.
    pub(crate) const fn given(&self) -> usize {
        self.segments.len()
    }

    /// The text of the segment given at `index`, or nothing past the last one. A reader
    /// that gives one source text many times copies it from here, so it holds no copy
    /// outside the output.
    pub(crate) fn text_at(&self, index: usize) -> &str {
        self.segments.get(index).map_or("", |s| s.text.as_str())
    }

    /// Check a part name: its length budget, and no character section 5.5.3 forbids.
    pub(crate) fn check_part(part: &str) -> Result<(), Failure> {
        if wide(part.chars().count()) > MAX_PART_CHARS {
            return Err(Failure::Budget {
                budget: BudgetName::Part,
                limit: MAX_PART_CHARS,
            });
        }
        if part.is_empty() || part.chars().any(forbidden) {
            return Err(Failure::Malformed);
        }
        Ok(())
    }

    /// Add the segment `part` + `suffix` with `text`. The part was checked; the suffix is
    /// ASCII.
    pub(crate) fn push(
        &mut self,
        part: &str,
        suffix: &str,
        span: ByteSpan,
        text: String,
        role: &str,
    ) -> Result<(), Failure> {
        self.push_in(part, part, suffix, span, text, role)
    }

    /// Add a segment whose text sits in `part` and whose locator is `owner` + `suffix`:
    /// the part that names the place, which may differ from the part that stores the text.
    /// Both were checked; the suffix is ASCII.
    pub(crate) fn push_in(
        &mut self,
        part: &str,
        owner: &str,
        suffix: &str,
        span: ByteSpan,
        text: String,
        role: &str,
    ) -> Result<(), Failure> {
        self.charge_entry()?;
        self.room(text.len(), 0)?;
        let locator_budget = |limit| Failure::Budget {
            budget: BudgetName::Locator,
            limit,
        };
        if wide(owner.chars().count()).saturating_add(wide(suffix.len())) > MAX_LOCATOR_CHARS {
            return Err(locator_budget(MAX_LOCATOR_CHARS));
        }
        let locator = format!("{owner}{suffix}");
        if wide(escaped_len(&locator)) > MAX_ESCAPED_LOCATOR_CHARS {
            return Err(locator_budget(MAX_ESCAPED_LOCATOR_CHARS));
        }
        self.text = self.text.saturating_add(wide(text.len()));
        // Every office locator is `owner` + a `#` suffix naming an element in the part,
        // except the expanded copies that `push_expanded` adds.
        self.segments.push(
            Segment::new(part, locator, span, text, CONTEXT, role)
                .with_kind(OriginKind::Element.as_str()),
        );
        Ok(())
    }

    /// Add a segment like `push`, for a place that no XML element occupies: a later
    /// occurrence of a repeated ODS cell, whose locator names a grid place. It carries no
    /// kind, so the origin reads as a resource place.
    pub(crate) fn push_expanded(
        &mut self,
        part: &str,
        suffix: &str,
        span: ByteSpan,
        text: String,
        role: &str,
    ) -> Result<(), Failure> {
        self.push(part, suffix, span, text, role)?;
        if let Some(segment) = self.segments.last_mut() {
            segment.kind = None;
        }
        Ok(())
    }

    /// Add a skipped entry for `part`, with its media type when it has a non-empty one of
    /// at most [`MAX_MEDIA_TYPE_BYTES`]. The entry is charged before it is built, so the
    /// entries held never pass the segment budget, and each holds at most a part name
    /// within its budget and a media type within the bound.
    pub(crate) fn skip(&mut self, part: &str, media_type: Option<&str>) -> Result<(), Failure> {
        self.charge_entry()?;
        Self::check_part(part)?;
        let entry = Unsupported::new(part);
        let entry = match media_type {
            Some(t) if !t.is_empty() && t.len() <= MAX_MEDIA_TYPE_BYTES => entry.with_media_type(t),
            _ => entry,
        };
        self.unsupported.push(entry);
        Ok(())
    }

    /// Add a skipped entry for the place `locator` inside `part`. The entry is charged and
    /// the part checked before the locator is built; the locator must then fit its
    /// budgets.
    pub(crate) fn skip_at(
        &mut self,
        part: &str,
        locator: std::fmt::Arguments<'_>,
    ) -> Result<(), Failure> {
        self.charge_entry()?;
        Self::check_part(part)?;
        let locator = locator.to_string();
        let locator_budget = |limit| Failure::Budget {
            budget: BudgetName::Locator,
            limit,
        };
        if wide(locator.chars().count()) > MAX_LOCATOR_CHARS {
            return Err(locator_budget(MAX_LOCATOR_CHARS));
        }
        if wide(escaped_len(&locator)) > MAX_ESCAPED_LOCATOR_CHARS {
            return Err(locator_budget(MAX_ESCAPED_LOCATOR_CHARS));
        }
        if locator.is_empty() || locator.chars().any(forbidden) {
            return Err(Failure::Malformed);
        }
        self.unsupported
            .push(Unsupported::new(part).with_locator(locator));
        Ok(())
    }

    /// The result: `extracted` with segments, else `empty`.
    fn finish(self) -> Extraction {
        let outcome = if self.segments.is_empty() {
            ReadOutcome::Empty
        } else {
            ReadOutcome::Extracted
        };
        Extraction::new(outcome, self.segments, self.unsupported)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

    use std::io::{Cursor, Write as _};

    use slopvac_extract::{BinaryFormat, BudgetName, Failure};
    use zip::write::{SimpleFileOptions, ZipWriter};

    use super::{MAX_MEDIA_TYPE_BYTES, Output, OutputLimits, run};
    use crate::limits::Limits;

    /// A docx whose body holds the paragraphs `texts`.
    fn docx(texts: &[&str]) -> Vec<u8> {
        let mut body = String::new();
        for t in texts {
            body.push_str("<w:p><w:r><w:t>");
            body.push_str(t);
            body.push_str("</w:t></w:r></w:p>");
        }
        let main =
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml";
        let entries = [
            (
                "[Content_Types].xml",
                format!(
                    r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Override PartName="/word/document.xml" ContentType="{main}"/></Types>"#
                ),
            ),
            (
                "_rels/.rels",
                concat!(
                    r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
                    r#"<Relationship Id="r" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>"#,
                    "</Relationships>",
                )
                .to_owned(),
            ),
            (
                "word/document.xml",
                format!(
                    r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{body}</w:body></w:document>"#
                ),
            ),
        ];
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in entries {
            writer
                .start_file(name, SimpleFileOptions::default())
                .expect("start entry");
            writer.write_all(data.as_bytes()).expect("write entry");
        }
        writer.finish().expect("finish").into_inner()
    }

    fn with(segments: u64, text_bytes: u64, texts: &[&str]) -> Result<usize, Failure> {
        let budget = OutputLimits {
            segments,
            text_bytes,
        };
        run(BinaryFormat::Docx, &docx(texts), &Limits::default(), budget).map(|e| e.segments.len())
    }

    #[test]
    fn the_segment_budget_counts_every_segment() {
        assert_eq!(with(2, 100, &["One.", "Two."]), Ok(2));
        assert_eq!(
            with(2, 100, &["One.", "Two.", "Three."]),
            Err(Failure::Budget {
                budget: BudgetName::Segments,
                limit: 2,
            })
        );
    }

    #[test]
    fn the_text_budget_counts_the_bytes_of_all_segments() {
        assert_eq!(with(10, 8, &["One.", "Two."]), Ok(2));
        assert_eq!(
            with(10, 8, &["One.", "Two.", "3"]),
            Err(Failure::Budget {
                budget: BudgetName::Text,
                limit: 8,
            })
        );
    }

    /// A skipped entry is charged before it is built, and it keeps a media type of up to
    /// the bound, not one past it.
    #[test]
    fn a_skipped_entry_is_charged_and_keeps_a_media_type_within_the_bound() {
        let mut out = Output::new(OutputLimits {
            segments: 3,
            text_bytes: 0,
        });
        let at = "a".repeat(MAX_MEDIA_TYPE_BYTES);
        let past = "a".repeat(MAX_MEDIA_TYPE_BYTES + 1);
        assert_eq!(out.skip("a", Some(&at)), Ok(()));
        assert_eq!(out.skip("b", Some(&past)), Ok(()));
        assert_eq!(out.skip("c", Some("")), Ok(()));
        assert_eq!(
            out.skip("d", Some("text/plain")),
            Err(Failure::Budget {
                budget: BudgetName::Segments,
                limit: 3,
            })
        );
        let kept: Vec<Option<usize>> = out
            .unsupported
            .iter()
            .map(|u| u.media_type.as_ref().map(String::len))
            .collect();
        assert_eq!(kept, [Some(MAX_MEDIA_TYPE_BYTES), None, None]);
    }
}
