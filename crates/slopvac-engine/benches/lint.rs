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

use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use divan::{Bencher, black_box};
use slopvac_engine::{CORE_PACK, Engine, Input, Settings};
use slopvac_model::{GenreRef, GenreResult, GenreSource, NonEmptyString, PackId};
use slopvac_rules::{CompileOptions, RuleSet};

/// The core category files, read once by `main` before any bench runs.
static CORE_SOURCES: OnceLock<Vec<(PathBuf, String)>> = OnceLock::new();

/// The Markdown fixtures of `scripts/perf/fixtures`, read once by `main`.
static FIXTURES: OnceLock<Vec<(&'static str, String)>> = OnceLock::new();

/// The fixtures that `lint_markdown` runs on.
const FIXTURE_NAMES: [&str; 2] = ["clean.md", "readme.md"];

fn main() -> io::Result<()> {
    // `main` runs once, so the cells are empty.
    let _ = CORE_SOURCES.set(read_core_sources()?);
    let _ = FIXTURES.set(read_fixtures()?);
    divan::main();
    Ok(())
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The core category files as the binary embeds them: every file of
/// `crates/slopvac-plugin-loader/core/categories`, read before any timed loop starts, because
/// the binary compiles them in and reads no file.
fn read_core_sources() -> io::Result<Vec<(PathBuf, String)>> {
    let dir = repo_root().join("crates/slopvac-plugin-loader/core/categories");
    let mut files = Vec::new();
    for entry in std::fs::read_dir(&dir)? {
        let path = entry?.path();
        if path.extension().is_some_and(|ext| ext == "json") {
            files.push(path);
        }
    }
    files.sort();
    files
        .into_iter()
        .map(|path| {
            let text = std::fs::read_to_string(&path)?;
            let name = path
                .file_name()
                .map(PathBuf::from)
                .ok_or_else(|| io::Error::other("a category path has no file name"))?;
            Ok((name, text))
        })
        .collect()
}

/// The sources that `main` read.
fn core_sources() -> Vec<(PathBuf, String)> {
    CORE_SOURCES.get().cloned().unwrap_or_default()
}

/// An engine with `sources` compiled as the `core` pack (`crates/slopvac/src/rule_catalog.rs`,
/// `core`) at the `normal` profile and the default `reference` genre.
fn core_engine(sources: Vec<(PathBuf, String)>) -> Engine {
    let pack = PackId::new(CORE_PACK).expect("core is a valid pack id");
    // The core patterns are trusted, as in the embedded core load.
    let options = CompileOptions {
        trusted_patterns: true,
        ..CompileOptions::default()
    };
    let rules = RuleSet::from_sources(&pack, sources, &options).expect("compile core");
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

fn read_fixtures() -> io::Result<Vec<(&'static str, String)>> {
    FIXTURE_NAMES
        .into_iter()
        .map(|name| {
            let path = repo_root().join("scripts/perf/fixtures").join(name);
            std::fs::read_to_string(path).map(|text| (name, text))
        })
        .collect()
}

/// The text of the fixture that `main` read.
fn fixture(name: &str) -> &'static str {
    FIXTURES
        .get()
        .and_then(|all| all.iter().find(|(n, _)| *n == name))
        .map_or_else(|| panic!("fixture {name} was not read"), |(_, text)| text)
}

/// Lint a Markdown fixture of `scripts/perf/fixtures`: `clean.md` (252 bytes) and `readme.md`
/// (27 KB), the inputs of the binary scenarios `lint fixture` and `lint README`.
#[divan::bench(args = FIXTURE_NAMES, sample_count = 20)]
fn lint_markdown(bencher: Bencher<'_, '_>, name: &str) {
    let engine = core_engine(core_sources());
    let text = fixture(name);
    bencher.bench_local(|| {
        black_box(
            engine
                .lint(&Input::markdown(name, black_box(text)))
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
