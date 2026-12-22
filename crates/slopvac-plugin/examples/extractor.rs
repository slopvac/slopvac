//! An extractor plugin: splits a `.para` file into one prose segment per paragraph.
//!
//! Build with `cargo build -p slopvac-plugin --example extractor`. The manifest entry is
//! `{ kind = "extractor", id = "paragraphs", suffixes = [".para"] }`.

use slopvac_plugin::{Context, Document, HookError, Plugin, Segment, SetupError, Span};

fn paragraphs(doc: &Document, _ctx: &Context) -> Result<Vec<Segment>, HookError> {
    if doc.text.contains('\0') {
        return Err(HookError::document_invalid("the document holds a NUL byte"));
    }
    let mut segments = Vec::new();
    let mut start = 0;
    for (at, gap) in doc.text.match_indices("\n\n").chain([(doc.text.len(), "")]) {
        if doc.text[start..at].trim().is_empty() {
            start = at + gap.len();
            continue;
        }
        segments.push(Segment::new(Span::new(start as u64, at as u64), "prose"));
        start = at + gap.len();
    }
    Ok(segments)
}

fn main() -> Result<(), SetupError> {
    Plugin::new("example-extractor", "1.0.0")?
        .extractor("paragraphs", &[".para"], paragraphs)?
        .run()
}
