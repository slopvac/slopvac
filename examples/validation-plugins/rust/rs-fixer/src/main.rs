//! Validation plugin `rs-fixer`: the fixer sentinel and its refusal on the Rust SDK.
//!
//! The hook `probe` replaces the ASCII word `robust` inside the first finding that holds it
//! with `vpfixed`. When the text holds `vp-refuse`, it names that finding but edits byte 0 to
//! 1, outside the finding's span, which the SDK refuses before it answers (`internal-error`).

use slopvac_plugin::{Context, Document, Edit, Finding, HookError, Plugin, SetupError, Span};

fn probe(doc: &Document, findings: &[Finding], _ctx: &Context) -> Result<Vec<Edit>, HookError> {
    if doc.text.contains('\0') {
        return Err(HookError::document_invalid("the document holds a NUL byte"));
    }
    let refuse = doc.text.contains("vp-refuse");
    for (index, finding) in findings.iter().enumerate() {
        let (Ok(start), Ok(end)) = (
            usize::try_from(finding.span.start),
            usize::try_from(finding.span.end),
        ) else {
            continue;
        };
        let Some(at) = doc.text.get(start..end).and_then(|t| t.find("robust")) else {
            continue;
        };
        let span = if refuse {
            Span::new(0, 1)
        } else {
            let at = (start + at) as u64;
            Span::new(at, at + 6)
        };
        return Ok(vec![Edit::new(index, span, "vpfixed")]);
    }
    Ok(Vec::new())
}

fn main() -> Result<(), SetupError> {
    Plugin::new("rs-fixer", "1.0.0")?
        .fixer("probe", probe)?
        .run()
}
