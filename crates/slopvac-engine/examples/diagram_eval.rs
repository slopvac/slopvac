//! Lint diagram samples with the diagram rule plugin and print the findings as JSON.
//!
//! `cargo run -p slopvac-engine --example diagram_eval -- <file>...` reads Markdown
//! (`.md`) and diagram files (`.mmd`, `.puml`, `.drawio`, ...) and prints one JSON object
//! per file: `{"file", "findings": [{"rule", "line", "matched"}]}`. `evals/diagrams.py`
//! scores that output against the hand labels. This is eval tooling, not a public interface.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]
#![allow(
    clippy::print_stderr,
    clippy::print_stdout,
    reason = "example binary: it prints its report to the terminal"
)]

use std::process::ExitCode;

use serde_json::json;
use slopvac_diagrams::Format;
use slopvac_engine::{CORE_PLUGIN, Engine, Input, Settings, diagram_rule_set};
use slopvac_model::{GenreRef, GenreResult, GenreSource, NonEmptyString, PluginId};

fn settings() -> Settings {
    Settings::new(
        NonEmptyString::new("normal").expect("non-empty"),
        GenreResult {
            id: GenreRef::new("reference").expect("genre id"),
            source: GenreSource::Default,
            reasons: Vec::new(),
        },
    )
}

/// Prints one error line to stderr with control characters escaped, so that a hostile path
/// or message cannot drive the terminal or a CI log.
fn fail(message: &str) {
    eprintln!("{}", slopvac_sanitize::line(message));
}

fn main() -> ExitCode {
    let plugin = PluginId::new(CORE_PLUGIN).expect("pack id");
    let set = match diagram_rule_set(&plugin) {
        Ok(set) => set,
        Err(e) => {
            fail(&e.to_string());
            return ExitCode::from(2);
        }
    };
    let engine = match Engine::new(vec![set], settings()) {
        Ok(engine) => engine,
        Err(e) => {
            fail(&e.to_string());
            return ExitCode::from(2);
        }
    };
    let mut out = Vec::new();
    for path in std::env::args().skip(1) {
        let read = slopvac_fs::read_capped_regular_to_string(
            std::path::Path::new(&path),
            slopvac_engine::MAX_FILE_BYTES,
            slopvac_fs::ReadOptions::new(),
        );
        let source = match read {
            Ok(text) => text,
            Err(e) => {
                fail(&format!("{path}: {e}"));
                return ExitCode::from(2);
            }
        };
        let is_markdown = std::path::Path::new(&path)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("md"));
        let input = if is_markdown {
            Input::markdown(&path, &source)
        } else if let Some(format) = Format::from_path(&path) {
            Input::diagram(&path, &source, format)
        } else {
            fail(&format!("{path}: not a Markdown or diagram file"));
            return ExitCode::from(2);
        };
        let doc = match engine.lint(&input) {
            Ok(doc) => doc,
            Err(e) => {
                fail(&format!("{path}: {e}"));
                return ExitCode::from(2);
            }
        };
        let findings: Vec<_> = doc
            .findings
            .iter()
            .map(|f| {
                let id = f.rule_id().as_str();
                let rule = id.split_once(':').map_or(id, |(_, local)| local);
                json!({"rule": rule, "line": f.start().line(), "matched": f.matched_text()})
            })
            .collect();
        out.push(json!({"file": path, "findings": findings}));
    }
    println!("{}", serde_json::Value::Array(out));
    ExitCode::SUCCESS
}
