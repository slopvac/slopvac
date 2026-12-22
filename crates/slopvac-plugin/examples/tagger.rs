//! A tagger plugin: tags each Markdown code fence marker as `code`.
//!
//! Build with `cargo build -p slopvac-plugin --example tagger`. The manifest entry is
//! `{ kind = "tagger", id = "fences", tags = ["code"] }`.

use slopvac_plugin::{Context, Document, HookError, Plugin, SetupError, Span, Tag};

fn fences(doc: &Document, _ctx: &Context) -> Result<Vec<Tag>, HookError> {
    if doc.text.contains('\0') {
        return Err(HookError::document_invalid("the document holds a NUL byte"));
    }
    Ok(doc
        .text
        .match_indices("```")
        .map(|(at, marker)| {
            Tag::new(
                "code",
                Span::new(at as u64, (at + marker.len()) as u64),
                1.0,
                "fence",
            )
        })
        .collect())
}

fn main() -> Result<(), SetupError> {
    Plugin::new("example-tagger", "1.0.0")?
        .tagger("fences", &["code"], fences)?
        .run()
}
