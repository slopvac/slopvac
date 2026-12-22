//! A scorer plugin: scores a document by its findings per 100 words.
//!
//! Build with `cargo build -p slopvac-plugin --example scorer`. The manifest entry is
//! `{ kind = "scorer", id = "density" }`.

use slopvac_plugin::{Context, Document, Finding, HookError, Plugin, SetupError};

fn density(doc: &Document, findings: &[Finding], _ctx: &Context) -> Result<f64, HookError> {
    if doc.text.contains('\0') {
        return Err(HookError::document_invalid("the document holds a NUL byte"));
    }
    let count = |n: usize| f64::from(u32::try_from(n).unwrap_or(u32::MAX));
    let words = doc.text.split_whitespace().count().max(1);
    Ok(count(findings.len()) * 100.0 / count(words))
}

fn main() -> Result<(), SetupError> {
    Plugin::new("example-scorer", "1.0.0")?
        .scorer("density", density)?
        .run()
}
