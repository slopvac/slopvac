//! A reporter plugin: renders one line per finding as `path: rule`.
//!
//! Build with `cargo build -p slopvac-plugin --example reporter`. The manifest entry is
//! `{ kind = "reporter", id = "lines" }`.

use serde_json::{Map, Value};
use slopvac_plugin::{Context, HookError, Plugin, Rendered, SetupError};

#[expect(
    clippy::unnecessary_wraps,
    reason = "a hook returns the shape of its trait"
)]
fn lines(
    report: &Value,
    _options: &Map<String, Value>,
    _ctx: &Context,
) -> Result<Rendered, HookError> {
    let mut output = String::new();
    let documents = report
        .get("documents")
        .and_then(Value::as_array)
        .into_iter()
        .flatten();
    for document in documents {
        let path = document
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or("<unknown>");
        let findings = document
            .get("findings")
            .and_then(Value::as_array)
            .into_iter()
            .flatten();
        for finding in findings {
            let rule = finding
                .get("rule_id")
                .and_then(Value::as_str)
                .unwrap_or("<unknown>");
            output.push_str(path);
            output.push_str(": ");
            output.push_str(rule);
            output.push('\n');
        }
    }
    Ok(Rendered::new(output))
}

fn main() -> Result<(), SetupError> {
    Plugin::new("example-reporter", "1.0.0")?
        .reporter("lines", lines)?
        .run()
}
