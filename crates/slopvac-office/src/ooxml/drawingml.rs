//! The `DrawingML` text body walker that the presentation extractors share.
//!
//! A text body (`a:txBody`, or the `p188:txBody` of a modern comment) holds `a:p`
//! paragraphs. The text of a paragraph is the `a:t` of its runs (`a:r`) and of its fields
//! (`a:fld`, whose `a:t` is the cached result), with an `a:br` as a line break. Paragraph
//! and run properties, and the end-of-paragraph properties, hold no text.
//! Reference: ECMA-376 Part 1, section 21.1.2 (`DrawingML` text).

use std::ops::Range;

use slopvac_extract::Failure;

use super::opc::elements;
use crate::extract::Output;
use crate::xml::{Element, Node};

/// The `DrawingML` main namespace.
pub(crate) const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";

/// The text of one `a:p` and the part bytes it came from.
pub(crate) struct Text {
    pub(crate) text: String,
    pub(crate) bytes: Range<usize>,
}

/// The `a:p` children of the text body `body`, in order.
pub(crate) fn paragraphs(body: Element<'_>) -> impl Iterator<Item = Element<'_>> {
    elements(body).filter(|e| e.has_name(Some(A), "p"))
}

/// The text of the paragraph `p`, charged to the text budget of `out` as it grows, or
/// `None` when it is blank. The bytes span the text and breaks, not the properties.
pub(crate) fn text(p: Element<'_>, out: &Output) -> Result<Option<Text>, Failure> {
    let mut text = String::new();
    let mut bytes: Option<Range<usize>> = None;
    let mut cover = |span: Range<usize>| {
        bytes = Some(bytes.take().map_or(span.clone(), |b| {
            b.start.min(span.start)..b.end.max(span.end)
        }));
    };
    for child in elements(p) {
        if child.has_name(Some(A), "br") {
            out.room(text.len(), 1)?;
            text.push('\n');
            cover(child.span());
        } else if child.has_name(Some(A), "r") || child.has_name(Some(A), "fld") {
            for t in elements(child).filter(|e| e.has_name(Some(A), "t")) {
                for node in t.children() {
                    if let Node::Text(run) = node {
                        out.room(text.len(), run.text().len())?;
                        text.push_str(run.text());
                        cover(run.span());
                    }
                }
            }
        }
    }
    Ok(match bytes {
        Some(bytes) if !text.trim().is_empty() => Some(Text { text, bytes }),
        _ => None,
    })
}
