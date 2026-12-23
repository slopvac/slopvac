//! Validation plugin `rs-extractor`: the extractor sentinel and its refusal on the Rust SDK.
//!
//! The hook `probe` returns the whole `.vp` document as one `vp-segment` segment. When the
//! text holds `vp-refuse`, the segment ends one byte past the text, which the SDK refuses
//! before it answers (`internal-error`).

use slopvac_plugin::{Context, Document, HookError, Plugin, Segment, SetupError, Span};

fn probe(doc: &Document, _ctx: &Context) -> Result<Vec<Segment>, HookError> {
    if doc.text.contains('\0') {
        return Err(HookError::document_invalid("the document holds a NUL byte"));
    }
    if doc.text.is_empty() {
        return Ok(Vec::new());
    }
    let len = doc.text.len() as u64;
    let end = if doc.text.contains("vp-refuse") {
        len + 1
    } else {
        len
    };
    Ok(vec![Segment::new(Span::new(0, end), "vp-segment")])
}

fn main() -> Result<(), SetupError> {
    Plugin::new("rs-extractor", "1.0.0")?
        .extractor("probe", &[".vp"], probe)?
        .run()
}
