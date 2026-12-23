//! Validation plugin `rs-scorer`: the scorer sentinel and its refusal on the Rust SDK.
//!
//! The hook `probe` scores every document 142.5, a valid score above 100. When the text holds
//! `vp-refuse`, it scores -1, which the SDK refuses before it answers (`internal-error`).

use slopvac_plugin::{Context, Document, Finding, HookError, Plugin, SetupError};

fn probe(doc: &Document, _findings: &[Finding], _ctx: &Context) -> Result<f64, HookError> {
    if doc.text.contains('\0') {
        return Err(HookError::document_invalid("the document holds a NUL byte"));
    }
    Ok(if doc.text.contains("vp-refuse") {
        -1.0
    } else {
        142.5
    })
}

fn main() -> Result<(), SetupError> {
    Plugin::new("rs-scorer", "1.0.0")?
        .scorer("probe", probe)?
        .run()
}
