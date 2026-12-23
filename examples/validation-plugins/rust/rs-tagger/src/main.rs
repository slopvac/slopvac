//! Validation plugin `rs-tagger`: the tagger sentinel and its refusal on the Rust SDK.
//!
//! The hook `probe` tags the whole document `vp-tag`. When the text holds `vp-refuse`, the tag
//! ends one byte past the text, which the SDK refuses before it answers (`internal-error`).

use slopvac_plugin::{Context, Document, HookError, Plugin, SetupError, Span, Tag};

fn probe(doc: &Document, _ctx: &Context) -> Result<Vec<Tag>, HookError> {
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
    Ok(vec![Tag::new("vp-tag", Span::new(0, end), 1.0, "VP")])
}

fn main() -> Result<(), SetupError> {
    Plugin::new("rs-tagger", "1.0.0")?
        .tagger("probe", &["vp-tag"], probe)?
        .run()
}
