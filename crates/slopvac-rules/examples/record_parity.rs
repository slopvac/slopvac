//! Records the spans of the parity corpus with the shipped matcher.
//!
//! Usage: `cargo run -p slopvac-rules --example record-parity -- <texts.json>`
//!
//! The file holds `{"texts": [...]}`. The example loads the core category files with the
//! options of the embedded core load (trusted patterns, on the JIT), runs every lexical rule
//! over every text and prints one JSON array to stdout: one `[rule, hits]` pair per rule in
//! qualified-id order, where `hits` lists `[text index, spans]` for each text the rule matches,
//! in text order. A span is `[start, end]` in code points, the offsets of
//! `tests/fixtures/pattern-parity.json`. `tests/fixtures/record_parity.py` writes that file
//! from this output.
#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "example binary: it prints its record and its failure to the terminal"
)]

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::{Value, json};
use slopvac_model::PluginId;
use slopvac_rules::{CompileOptions, RuleSet};

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let (Some(path), None) = (args.next(), args.next()) else {
        eprintln!("usage: record-parity <texts.json>");
        return ExitCode::from(2);
    };
    match record(Path::new(&path)) {
        Ok(out) => {
            println!("{out}");
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("record-parity: {message}");
            ExitCode::from(2)
        }
    }
}

fn core_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../slopvac-plugin-loader/core/categories")
}

fn record(path: &Path) -> Result<Value, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let value: Value =
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let texts: Vec<&str> = value["texts"]
        .as_array()
        .ok_or("the file has no \"texts\" array")?
        .iter()
        .map(|t| t.as_str().ok_or("a text is not a string"))
        .collect::<Result<_, _>>()?;
    let options = CompileOptions {
        trusted_patterns: true,
        jit: true,
        ..CompileOptions::default()
    };
    let plugin = PluginId::new("core").map_err(|e| e.to_string())?;
    let set = RuleSet::load_dir(&plugin, &core_dir(), &options).map_err(|e| e.to_string())?;
    let mut lexical: Vec<_> = set
        .rules()
        .filter(|r| r.matcher().is_some() && r.kind() != slopvac_rules::MatchKind::Metric)
        .collect();
    lexical.sort_by(|a, b| a.id().local().cmp(b.id().local()));
    let mut out = Vec::with_capacity(lexical.len());
    for rule in lexical {
        let mut hits = Vec::new();
        for (index, text) in texts.iter().enumerate() {
            let found = rule
                .find_all(text)
                .map_err(|e| format!("{} on text {index}: {e}", rule.id().as_str()))?;
            if found.is_empty() {
                continue;
            }
            let spans: Vec<[usize; 2]> = found
                .into_iter()
                .map(|span| [code_points(text, span.start), code_points(text, span.end)])
                .collect();
            hits.push(json!([index, spans]));
        }
        out.push(json!([rule.id().local(), hits]));
    }
    Ok(Value::Array(out))
}

/// The code point offset of the byte offset `at`, which the matcher puts on a char boundary.
fn code_points(text: &str, at: usize) -> usize {
    text.char_indices().take_while(|(i, _)| *i < at).count()
}
