//! Validation plugin `rs-reporter`: the reporter sentinel and its control-character case on
//! the Rust SDK.
//!
//! The hook `probe` renders `{"producer":"VP","passed":<summary.passed>}`. The hook `bytes`
//! renders `vp` ESC, a newline, `::x` and a newline. The host escapes the control character
//! and the `::` at a line start on standard output, and writes the bytes unchanged to `--out`.
//! When a document path of the report holds `vp-refuse`, `probe` fails with `document-invalid`,
//! the SDK refusal: the host exits 2 and writes no report.

use serde_json::{Map, Value, json};
use slopvac_plugin::{Context, HookError, Plugin, Rendered, SetupError};

fn probe(
    report: &Value,
    _options: &Map<String, Value>,
    _ctx: &Context,
) -> Result<Rendered, HookError> {
    let refused = report["documents"].as_array().is_some_and(|docs| {
        docs.iter()
            .any(|d| d["path"].as_str().is_some_and(|p| p.contains("vp-refuse")))
    });
    if refused {
        return Err(HookError::document_invalid("vp refuses to render"));
    }
    let passed = report["summary"]["passed"].clone();
    let body = json!({"producer": "VP", "passed": passed});
    Ok(Rendered::new(body.to_string()).with_media_type("application/json"))
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "the hook trait returns a Result; this hook never fails"
)]
fn bytes(
    _report: &Value,
    _options: &Map<String, Value>,
    _ctx: &Context,
) -> Result<Rendered, HookError> {
    Ok(Rendered::new("vp\u{1b}\n::x\n"))
}

fn main() -> Result<(), SetupError> {
    Plugin::new("rs-reporter", "1.0.0")?
        .reporter("probe", probe)?
        .reporter("bytes", bytes)?
        .run()
}
