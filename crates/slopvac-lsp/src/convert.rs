//! Byte spans to LSP ranges in the negotiated position encoding.

use lsp_types::{Position, Range};
use slopvac_model::{PositionEncoding, SourceIndex, Span};

use crate::analysis::Item;

/// The LSP range of a byte span, or `None` if the span is not valid for the buffer.
pub(crate) fn span_range(
    index: &SourceIndex<'_>,
    span: Span,
    encoding: PositionEncoding,
) -> Option<Range> {
    Some(Range::new(
        offset_position(index, span.start(), encoding)?,
        offset_position(index, span.end(), encoding)?,
    ))
}

fn offset_position(
    index: &SourceIndex<'_>,
    offset: usize,
    encoding: PositionEncoding,
) -> Option<Position> {
    let (line, character) = index.lsp_position(offset, encoding).ok()?;
    Some(Position::new(
        u32::try_from(line).ok()?,
        u32::try_from(character).ok()?,
    ))
}

/// The range of an item. A whole-document item is empty at the start of its line.
pub(crate) fn item_range(
    index: &SourceIndex<'_>,
    item: &Item,
    encoding: PositionEncoding,
) -> Option<Range> {
    if let Some(span) = item.span {
        return span_range(index, span, encoding);
    }
    let line = u32::try_from(item.line).ok()?;
    Some(Range::new(Position::new(line, 0), Position::new(line, 0)))
}

fn key(p: Position) -> (u32, u32) {
    (p.line, p.character)
}

/// Whether two ranges share a point. Touching ranges count, so a cursor at either edge of a
/// finding finds it.
pub(crate) fn touches(a: Range, b: Range) -> bool {
    key(a.start) <= key(b.end) && key(b.start) <= key(a.end)
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    const ENCODINGS: [(&str, PositionEncoding); 3] = [
        ("utf-8", PositionEncoding::Utf8),
        ("utf-16", PositionEncoding::Utf16),
        ("utf-32", PositionEncoding::Utf32),
    ];

    fn vectors() -> Value {
        serde_json::from_str(include_str!(
            "../../../schemas/v3/conformance/positions/vectors.json"
        ))
        .unwrap()
    }

    fn number(v: &Value) -> u32 {
        u32::try_from(v.as_u64().unwrap()).unwrap()
    }

    fn position(v: &Value) -> Position {
        Position::new(number(&v["line"]), number(&v["character"]))
    }

    /// The server turns a finding's byte span into a range over the buffer it received, in the
    /// encoding it negotiated. Each `lsp_ranges` vector pins that range in all three encodings.
    #[test]
    fn every_lsp_ranges_vector_converts_to_its_range_in_each_encoding() {
        let v = vectors();
        let cases = v["lsp_ranges"].as_array().unwrap();
        assert!(!cases.is_empty(), "the vectors file has no lsp_ranges");
        for case in cases {
            let id = &case["id"];
            let document = case["document"].as_str().unwrap();
            let text = v["documents"][document]["text"].as_str().unwrap();
            let index = SourceIndex::buffer(text);
            let span = Span::new(
                usize::try_from(number(&case["span"]["start"])).unwrap(),
                usize::try_from(number(&case["span"]["end"])).unwrap(),
            )
            .unwrap();
            for (name, encoding) in ENCODINGS {
                let want = &case["expected"][name];
                assert_eq!(
                    span_range(&index, span, encoding),
                    Some(Range::new(position(&want["start"]), position(&want["end"]))),
                    "{id} {name}"
                );
            }
        }
    }
}
