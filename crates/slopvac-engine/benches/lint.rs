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
use slopvac_model::{GenreRef, GenreResult, GenreSource, NonEmptyString, PackId};
use slopvac_rules::{CompileOptions, RuleSet};

fn main() {
    divan::main();
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The core category files as the binary embeds them: every file of
/// `crates/slopvac-plugin-loader/core/categories`, read before any timed loop starts, because
/// the binary compiles them in and reads no file.
fn core_sources() -> Vec<(PathBuf, String)> {
    let dir = repo_root().join("crates/slopvac-plugin-loader/core/categories");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("read the core categories directory")
        .map(|entry| entry.expect("a directory entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect();
    files.sort();
    files
        .into_iter()
        .map(|path| {
            let text = std::fs::read_to_string(&path).expect("read a core category file");
            let name = PathBuf::from(path.file_name().expect("a file name"));
            (name, text)
        })
        .collect()
}

/// An engine with `sources` compiled as the `core` pack (`crates/slopvac/src/rule_catalog.rs`,
/// `core`) at the `normal` profile and the default `reference` genre.
fn core_engine(sources: Vec<(PathBuf, String)>) -> Engine {
    let pack = PackId::new(CORE_PACK).expect("core is a valid pack id");
    let rules =
        RuleSet::from_sources(&pack, sources, &CompileOptions::default()).expect("compile core");
    let settings = Settings::new(
        NonEmptyString::new("normal").expect("non-empty"),
        GenreResult {
            id: GenreRef::new("reference").expect("genre id"),
            source: GenreSource::Default,
            reasons: Vec::new(),
        },
    );
    Engine::new(vec![rules], settings).expect("build the engine")
}

fn fixture(name: &str) -> String {
    std::fs::read_to_string(repo_root().join("scripts/perf/fixtures").join(name))
        .unwrap_or_else(|e| panic!("read scripts/perf/fixtures/{name}: {e}"))
}

/// Lint a Markdown fixture of `scripts/perf/fixtures`: `clean.md` (252 bytes) and `readme.md`
/// (27 KB), the inputs of the binary scenarios `lint fixture` and `lint README`.
#[divan::bench(args = ["clean.md", "readme.md"], sample_count = 20)]
fn lint_markdown(bencher: Bencher<'_, '_>, name: &str) {
    let engine = core_engine(core_sources());
    let text = fixture(name);
    bencher.bench_local(|| {
        black_box(
            engine
                .lint(&Input::markdown(name, black_box(&text)))
                .expect("lint the fixture"),
        )
    });
}

/// Build the engine: compile the core rules and set up the engine. The category files are
/// read outside the timer, so the number holds no file I/O.
#[divan::bench(sample_count = 10)]
fn build_core_engine(bencher: Bencher<'_, '_>) {
    bencher
        .with_inputs(core_sources)
        .bench_local_values(core_engine);
}
