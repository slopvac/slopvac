//! Benchmarks for the engine's lint hot path, with the shipped core rules.
//!
//! Run them with `just bench`, or `cargo bench -p slopvac-engine --bench lint`. They are
//! local tools: no pull request job runs them. `docs/testing-rust.md`, "Benchmarks", says how
//! to read them.
//!
//! Each benchmark lints one input with an engine built once, outside the timed loop, so the
//! numbers hold the lint alone and not the rule compilation.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "bench code: a panic is a failed run"
)]

use std::path::{Path, PathBuf};

use divan::{Bencher, black_box};
use slopvac_engine::{CORE_PACK, Engine, Input, Settings};
use slopvac_model::{GenreId, GenreResult, GenreSource, NonEmptyString, PackId};
use slopvac_rules::{CompileOptions, RuleSet};

fn main() {
    divan::main();
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The core rules as the binary embeds them: every category file of
/// `crates/slopvac-rules/tests/fixtures/core-v3`, compiled as the `core` pack
/// (`crates/slopvac/src/rule_catalog.rs`, `core`).
fn core_rules() -> RuleSet {
    let dir = repo_root().join("crates/slopvac-rules/tests/fixtures/core-v3");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("read the core-v3 directory")
        .map(|entry| entry.expect("a directory entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect();
    files.sort();
    let sources = files.into_iter().map(|path| {
        let text = std::fs::read_to_string(&path).expect("read a core category file");
        let name = PathBuf::from(path.file_name().expect("a file name"));
        (name, text)
    });
    let pack = PackId::new(CORE_PACK).expect("core is a valid pack id");
    RuleSet::from_sources(&pack, sources, &CompileOptions::default()).expect("compile core")
}

/// An engine with the core rules at the `normal` profile and the default `reference` genre.
fn core_engine() -> Engine {
    let settings = Settings::new(
        NonEmptyString::new("normal").expect("non-empty"),
        GenreResult {
            id: GenreId::new("reference").expect("genre id"),
            source: GenreSource::Default,
            reasons: Vec::new(),
        },
    );
    Engine::new(vec![core_rules()], settings).expect("build the engine")
}

fn fixture(name: &str) -> String {
    std::fs::read_to_string(repo_root().join("scripts/perf/fixtures").join(name))
        .unwrap_or_else(|e| panic!("read scripts/perf/fixtures/{name}: {e}"))
}

/// Lint a Markdown fixture of `scripts/perf/fixtures`: `clean.md` (252 bytes) and `readme.md`
/// (27 KB), the inputs of the binary scenarios `lint fixture` and `lint README`.
#[divan::bench(args = ["clean.md", "readme.md"], sample_count = 20)]
fn lint_markdown(bencher: Bencher<'_, '_>, name: &str) {
    let engine = core_engine();
    let text = fixture(name);
    bencher.bench_local(|| {
        black_box(
            engine
                .lint(&Input::markdown(name, black_box(&text)))
                .expect("lint the fixture"),
        )
    });
}

/// Build the engine: compile the core rules and set up the engine.
#[divan::bench(sample_count = 10)]
fn build_core_engine() -> Engine {
    core_engine()
}
