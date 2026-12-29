//! A bare inventory label that opens a list: `Excluded:` or `Out of scope:` on a line of its
//! own, with the list on the next block. The list is the inventory, so the label is not a
//! negative inventory itself.

use crate::{BlockKind, DocumentView, Error, Pattern, Tag, TagSink, Tagger};

/// The tag the tagger emits.
const KIND: &str = "inventory-label";

/// The label, alone in its paragraph: one of the three phrases and a colon.
const LABEL: &str = r"^(?:excluded|not\s+included|out\s+of\s+scope)\s*:$";

/// The most bytes between the end of the label and the start of the list item that still
/// make the two adjacent: an LF blank line and a bullet marker with its space. The tagger sees
/// blocks, not the bytes between them, and any other block-level syntax between the two, such
/// as a thematic break, is longer. So is a CRLF blank line or an ordered marker: such a label
/// is not tagged, a known miss that keeps the tag precise.
const MAX_GAP: usize = 4;

/// Tags a bare inventory label whose next block is a list item.
pub struct InventoryLabelTagger {
    label: Pattern,
}

impl InventoryLabelTagger {
    /// Compile the pattern.
    pub fn new() -> Result<Self, Error> {
        Ok(Self {
            label: Pattern::new_caseless(LABEL)?,
        })
    }
}

impl Tagger for InventoryLabelTagger {
    fn id(&self) -> &'static str {
        "inventory-label"
    }

    fn emitted_tags(&self) -> Vec<&str> {
        vec![KIND]
    }

    fn tag(&self, doc: &dyn DocumentView) -> Result<Vec<Tag>, Error> {
        let mut sink = TagSink::unbounded();
        self.tag_into(doc, &mut sink)?;
        Ok(sink.into_tags())
    }

    fn tag_into(&self, doc: &dyn DocumentView, sink: &mut TagSink) -> Result<(), Error> {
        let blocks = doc.blocks();
        for pair in blocks.windows(2) {
            let (label, next) = (&pair[0], &pair[1]);
            let adjacent = next.span.start.saturating_sub(label.span.end) <= MAX_GAP;
            if label.kind == BlockKind::Paragraph
                && next.kind == BlockKind::ListItem
                && adjacent
                && self.label.is_match(label.text.trim())?
            {
                sink.push_with(|| Tag {
                    kind: KIND.to_string(),
                    span: label.span.clone(),
                    confidence: 1.0,
                    evidence: "inventory-label: bare label before a list".into(),
                })?;
            }
        }
        Ok(())
    }
}
