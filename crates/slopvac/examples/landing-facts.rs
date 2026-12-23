//! Write the facts the landing page states about the code, as JSON.
//!
//! `cargo run -p slopvac --example landing-facts -- <file>` writes the plugin hook kinds by
//! wire name, the agent harnesses with what each one supports, the comment languages by
//! discovery name, the extensionless source file names, the prose suffixes, the binary
//! format ids and the report formats. The docs build reads the file
//! (`scripts/docs/landing.py`), and `scripts/generated.py` keeps it in step with the code, so
//! the page cannot name a hook, a reviewer agent or a format the code does not have.
#![allow(clippy::expect_used, reason = "example code: a panic is a failed run")]

use std::collections::BTreeSet;
use std::path::PathBuf;

use serde_json::{Value, json};
use slopvac_agents::harness::{HARNESSES, Harness};
use slopvac_comments::Language;
use slopvac_engine::discover::FileKind;
use slopvac_extract::BinaryFormat;
use slopvac_fs::ProseKind;
use slopvac_plugins::HookKind;
use slopvac_report::Format;

fn harness(h: &Harness) -> Value {
    json!({
        "name": h.name,
        // Every harness has a steering file: the registry holds one for each.
        "steering": true,
        "skills": h.skill_path().expect("registry paths are valid").is_some(),
        "agents": h.agent_format().is_some(),
    })
}

fn main() -> std::io::Result<()> {
    let out = PathBuf::from(
        std::env::args()
            .nth(1)
            .expect("usage: landing-facts <file>"),
    );
    let hooks: Vec<&str> = HookKind::ALL.into_iter().map(HookKind::as_str).collect();
    let harnesses: Vec<Value> = HARNESSES.iter().map(harness).collect();
    // `Tsx` shares the discovery name `typescript`, so the set holds each language once.
    let languages: BTreeSet<&str> = Language::all().map(Language::name).collect();
    let file_names: BTreeSet<&str> = FileKind::source_file_names().collect();
    let prose: Vec<&str> = ProseKind::suffixes().map(|(suffix, _)| suffix).collect();
    let binary: Vec<&str> = BinaryFormat::ALL.iter().map(|f| f.as_str()).collect();
    let reports: Vec<&str> = Format::ALL.into_iter().map(Format::name).collect();
    let facts = json!({
        "hook_kinds": hooks,
        "harnesses": harnesses,
        "comment_languages": languages,
        "source_file_names": file_names,
        "prose_suffixes": prose,
        "binary_formats": binary,
        "report_formats": reports,
    });
    let mut text = serde_json::to_string_pretty(&facts).map_err(std::io::Error::other)?;
    text.push('\n');
    std::fs::write(out, text)
}
