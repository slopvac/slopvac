//! A fixer plugin: replaces the text of each selected finding with its upper-case form.
//!
//! Build with `cargo build -p slopvac-plugin --example fixer`. The manifest entry is
//! `{ kind = "fixer", id = "shout" }`.

use slopvac_plugin::{Context, Document, Edit, Finding, HookError, Plugin, SetupError};

fn shout(doc: &Document, findings: &[Finding], _ctx: &Context) -> Result<Vec<Edit>, HookError> {
    if doc.text.contains('\0') {
        return Err(HookError::document_invalid("the document holds a NUL byte"));
    }
    let mut edits = Vec::new();
    for (index, finding) in findings.iter().enumerate() {
        let range = usize::try_from(finding.span.start)
            .ok()
            .zip(usize::try_from(finding.span.end).ok());
        let Some(text) = range.and_then(|(start, end)| doc.text.get(start..end)) else {
            continue;
        };
        // Findings may overlap; keep only edits that start after the last one ends.
        if edits
            .last()
            .is_some_and(|last: &Edit| last.span.end > finding.span.start)
        {
            continue;
        }
        edits.push(Edit::new(index, finding.span, text.to_uppercase()));
    }
    Ok(edits)
}

fn main() -> Result<(), SetupError> {
    Plugin::new("example-fixer", "1.0.0")?
        .fixer("shout", shout)?
        .run()
}
