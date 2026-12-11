//! Bounds on what one extraction retains.
//!
//! A logical location repeats an identifier in every fragment. Without a cap, one long
//! identifier shared by many members costs identifier length times member count. The
//! identifier is clipped, and the fragment count and retained bytes are capped, so the
//! memory of one extraction grows linearly with its input.

use std::borrow::Cow;
use std::ops::Range;

use crate::{BudgetHit, ExtractionStatus, Fragment};

/// Most characters of an identifier or page name kept in a logical location.
pub const MAX_IDENT_CHARS: usize = 128;
/// Most fragments one extraction keeps.
pub const MAX_FRAGMENTS: usize = 100_000;
/// Most bytes of `logical` plus `text` one extraction keeps, summed over its fragments.
pub const MAX_RETAINED_BYTES: usize = 16 * 1024 * 1024;

/// Cap name: the fragment count.
pub(crate) const CAP_FRAGMENTS: &str = "fragments";
/// Cap name: the retained bytes of `logical` plus `text`.
pub(crate) const CAP_RETAINED_BYTES: &str = "retained-bytes";
/// Cap name: the inflated bytes of compressed draw.io pages.
pub(crate) const CAP_INFLATED_BYTES: &str = "inflated-bytes";
/// Cap name: the XML nodes of one draw.io file.
pub(crate) const CAP_XML_NODES: &str = "xml-nodes";
/// Cap name: the attributes of one XML element.
pub(crate) const CAP_XML_ATTRIBUTES: &str = "xml-attributes";
/// Cap name: the chunks of one PNG.
pub(crate) const CAP_PNG_CHUNKS: &str = "png-chunks";
/// Cap name: the data bytes of one PNG text chunk.
pub(crate) const CAP_PNG_CHUNK: &str = "png-chunk";
/// Cap name: the inflated bytes of PNG text chunks.
pub(crate) const CAP_PNG_INFLATED: &str = "png-inflated";

/// Most bytes one file may inflate, summed over its compressed PNG text chunk and its
/// compressed draw.io pages.
pub(crate) const MAX_INFLATED: u64 = 32 * 1024 * 1024;

/// Clip an identifier to [`MAX_IDENT_CHARS`] characters, ending in `…` when it was cut.
///
/// Clipping is idempotent, so an identifier clipped once stays valid for later pushes.
pub(crate) fn clip(ident: &str) -> Cow<'_, str> {
    match ident.char_indices().nth(MAX_IDENT_CHARS) {
        Some((end, _)) => Cow::Owned(format!("{}…", &ident[..end])),
        None => Cow::Borrowed(ident),
    }
}

/// The status for a sink that did or did not drop fragments.
pub(crate) fn status(hit: Option<BudgetHit>) -> ExtractionStatus {
    hit.map_or(ExtractionStatus::Ok, ExtractionStatus::BudgetExhausted)
}

/// Where a parsed source text sits in the host file.
#[derive(Clone)]
pub(crate) enum Origin {
    /// The text is the host text at `base`; spans are exact.
    Direct(usize),
    /// The text was decoded from `span`; every fragment reports that range.
    Whole(Range<usize>),
}

/// Collects fragments up to the caps. Once a cap is hit it drops every later fragment.
#[derive(Default)]
pub(crate) struct Sink {
    fragments: Vec<Fragment>,
    retained: usize,
    hit: Option<BudgetHit>,
}

impl Sink {
    /// Keep `fragment` unless a cap is reached. Return whether it was kept.
    pub(crate) fn push(&mut self, fragment: Fragment) -> bool {
        if self.hit.is_some() {
            return false;
        }
        let cost = fragment.logical.len() + fragment.text.as_ref().map_or(0, String::len);
        if self.fragments.len() >= MAX_FRAGMENTS {
            self.hit = Some(BudgetHit::new(CAP_FRAGMENTS, MAX_FRAGMENTS as u64));
            return false;
        }
        if self.retained.saturating_add(cost) > MAX_RETAINED_BYTES {
            self.hit = Some(BudgetHit::new(
                CAP_RETAINED_BYTES,
                MAX_RETAINED_BYTES as u64,
            ));
            return false;
        }
        self.retained += cost;
        self.fragments.push(fragment);
        true
    }

    /// Record that a label was over the retained-bytes cap without building it.
    pub(crate) fn exhaust_retained(&mut self) {
        self.hit
            .get_or_insert_with(|| BudgetHit::new(CAP_RETAINED_BYTES, MAX_RETAINED_BYTES as u64));
    }

    /// Whether a cap has been hit. Extractors stop reading when it is.
    pub(crate) fn is_full(&self) -> bool {
        self.hit.is_some()
    }

    /// The kept fragments, and the cap that dropped some, if any.
    pub(crate) fn finish(self) -> (Vec<Fragment>, Option<BudgetHit>) {
        (self.fragments, self.hit)
    }
}

/// The lines of one multi-line block (a note, a legend, an action), gathered into one label.
///
/// The label runs from the first kept byte of the first line to the last kept byte of the
/// last line. Between its lines lie indents and terminators that are not label text, so a
/// label of more than one line carries its lines joined by newlines as converted text. The
/// first line is held by reference, so a one-line block copies nothing.
#[derive(Default)]
pub(crate) struct Gather<'a> {
    span: Option<Range<usize>>,
    /// The first line's kept text.
    first: &'a str,
    /// The kept lines joined by newlines, built once a second line arrives.
    text: String,
    lines: usize,
    /// Whether the joined text would pass [`MAX_RETAINED_BYTES`].
    over: bool,
}

impl<'a> Gather<'a> {
    /// Add one line: its kept text and where that text sits.
    ///
    /// A line that would carry the joined text past [`MAX_RETAINED_BYTES`] is not copied,
    /// since no sink could keep the label. The gather drops the text it built and records
    /// that the label is over the cap; its span still grows, so later lines stay part of it.
    pub(crate) fn add(&mut self, span: Range<usize>, line: &'a str) {
        self.lines += 1;
        self.span = Some(match self.span.take() {
            Some(open) => open.start..span.end,
            None => span,
        });
        if self.over {
            return;
        }
        if self.lines == 1 {
            self.first = line;
            return;
        }
        let built = if self.lines == 2 {
            self.first.len()
        } else {
            self.text.len()
        };
        if built.saturating_add(1).saturating_add(line.len()) > MAX_RETAINED_BYTES {
            self.over = true;
            self.text = String::new();
            return;
        }
        if self.lines == 2 {
            self.text.push_str(self.first);
        }
        self.text.push('\n');
        self.text.push_str(line);
    }

    /// The gathered label, if any line was added. Empty the gather for the next block.
    pub(crate) fn take(&mut self) -> Option<Gathered<'a>> {
        let span = self.span.take()?;
        let first = std::mem::take(&mut self.first);
        let several = std::mem::replace(&mut self.lines, 0) > 1;
        let over = std::mem::replace(&mut self.over, false)
            || (!several && first.len() > MAX_RETAINED_BYTES);
        Some(Gathered {
            span,
            first,
            text: std::mem::take(&mut self.text),
            several,
            over,
        })
    }
}

/// One gathered block label.
pub(crate) struct Gathered<'a> {
    /// From the first kept byte of the first line to the last kept byte of the last line.
    span: Range<usize>,
    /// The first line's kept text.
    first: &'a str,
    /// The kept text of each line, joined by newlines, when there is more than one.
    text: String,
    /// Whether the label spans more than one line, so `span` holds bytes that are not label
    /// text.
    several: bool,
    /// Whether the label's text passes [`MAX_RETAINED_BYTES`].
    over: bool,
}

impl Gathered<'_> {
    /// Whether the label joins more than one line.
    pub(crate) fn several(&self) -> bool {
        self.several
    }

    /// The span and converted text of a label whose span addresses the source directly: the
    /// joined text only when the span holds more than one line. `None` when that joined text
    /// passes [`MAX_RETAINED_BYTES`].
    pub(crate) fn direct(self) -> Option<(Range<usize>, Option<String>)> {
        if !self.several {
            return Some((self.span, None));
        }
        (!self.over).then_some((self.span, Some(self.text)))
    }

    /// The span and text of a label decoded from `whole`: every label reports that range and
    /// carries its text. `None` when that text passes [`MAX_RETAINED_BYTES`].
    pub(crate) fn whole(self, whole: Range<usize>) -> Option<(Range<usize>, Option<String>)> {
        if self.over {
            return None;
        }
        let text = if self.several {
            self.text
        } else {
            self.first.to_owned()
        };
        Some((whole, Some(text)))
    }
}

#[cfg(test)]
mod tests {
    use super::{Gather, MAX_RETAINED_BYTES};

    // A line that would carry the joined text past the cap is not copied: no sink could keep
    // the label, so the gather records that and stops building it.
    #[test]
    fn an_oversized_final_line_is_not_copied() {
        let big = "x".repeat(MAX_RETAINED_BYTES);
        let mut gather = Gather::default();
        gather.add(0..4, "keys");
        gather.add(5..5 + big.len(), &big);
        assert!(
            gather.text.len() <= MAX_RETAINED_BYTES,
            "copied {}",
            gather.text.len()
        );
        let gathered = gather.take().map(super::Gathered::direct);
        assert!(
            matches!(gathered, Some(None)),
            "the label must be reported over the cap"
        );
    }

    // A one-line block addresses its text by span, so gathering it leaves the joined-text
    // buffer empty. The buffer is private, but it is where a copy would land: the public
    // result looks the same whether or not the line was copied.
    #[test]
    fn a_one_line_block_leaves_the_joined_text_buffer_empty() {
        let mut gather = Gather::default();
        gather.add(0..11, "keys rotate");
        assert_eq!(gather.text, "");
        let gathered = gather.take().and_then(super::Gathered::direct);
        assert_eq!(gathered, Some((0..11, None)));
    }
}
