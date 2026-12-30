//! Benchmarks for the engine's lint hot path, with the shipped core rules.
//!
//! Run them with `task bench`, or `cargo bench -p slopvac-engine --bench lint`. `CodSpeed` runs
//! them in CI (`.github/workflows/codspeed.yml`) with `--features codspeed`, which swaps divan
//! for its compat crate, and reports; no benchmark asserts a time.
//! `docs/testing-rust.md`, "Benchmarks", says how to read them.
//!
//! Each benchmark lints one input with an engine built once, outside the timed loop, so the
//! numbers hold the lint alone and not the rule compilation. Every input is read or built
//! before the timer starts: the timed region does no file I/O.
//!
//! The benchmarks are `lint_markdown` (the whole pipeline on two fixtures), `diagram_restatement`
//! (the paragraph-against-diagram-labels check, in three sizes), `lexical_rules` (a text built
//! from the lexical rules' own examples, in two sizes), `long_line_matches` (many matches on one
//! line, in three sizes), `accuracy_subset` (one committed document per genre of the eval
//! corpus) and `build_core_engine`.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "bench code: a panic is a failed run"
)]

use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

// The `codspeed` feature swaps the benchmark harness for CodSpeed's compat crate. Outside CodSpeed
// simulation the macros of both crates expand to `::divan`, so the compat crate takes that name
// here, in place of the plain dev-dependency.
#[cfg(feature = "codspeed")]
extern crate codspeed_divan_compat as divan;
use divan::{Bencher, black_box};
use serde_json::Value;
use slopvac_engine::{CORE_PLUGIN, Engine, Input, Settings, diagram_rule_set};
use slopvac_model::{GenreRef, GenreResult, GenreSource, NonEmptyString, PluginId};
use slopvac_rules::{CompileOptions, RuleSet};

/// The core category files, read once by `main` before any bench runs.
static CORE_SOURCES: OnceLock<Vec<(PathBuf, String)>> = OnceLock::new();

/// The Markdown fixtures of `scripts/perf/fixtures`, read once by `main`.
static FIXTURES: OnceLock<Vec<(&'static str, String)>> = OnceLock::new();

/// The fixtures that `lint_markdown` runs on.
const FIXTURE_NAMES: [&str; 2] = ["clean.md", "readme.md"];

/// The `bad` example of every lexical rule (`tokens`, `pattern` and `substitution`) of the core
/// rules, one sentence each, in file and rule order. `main` builds it.
static LEXICAL_SENTENCES: OnceLock<Vec<String>> = OnceLock::new();

/// One committed document of each genre of the eval corpus, as `(id, text)`, read by `main`.
static CORPUS_SUBSET: OnceLock<Vec<(String, String)>> = OnceLock::new();

fn main() -> io::Result<()> {
    // `main` runs once, so the cells are empty.
    let sources = read_core_sources()?;
    let _ = LEXICAL_SENTENCES.set(lexical_sentences(&sources)?);
    let _ = CORE_SOURCES.set(sources);
    let _ = FIXTURES.set(read_fixtures()?);
    let _ = CORPUS_SUBSET.set(read_corpus_subset()?);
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

/// The settings of every benchmark: the `normal` profile and the `reference` genre, set here
/// and not taken from the defaults, so a change of a default never moves a number.
fn pinned_settings() -> Settings {
    Settings::new(
        NonEmptyString::new("normal").expect("non-empty"),
        GenreResult {
            id: GenreRef::new("reference").expect("genre id"),
            source: GenreSource::Default,
            reasons: Vec::new(),
        },
    )
}

/// An engine with `sources` compiled as the `core` plugin (`crates/slopvac/src/rule_catalog.rs`,
/// `core`) at the pinned settings.
fn core_engine(sources: Vec<(PathBuf, String)>) -> Engine {
    let plugin = PluginId::new(CORE_PLUGIN).expect("core is a valid pack id");
    // The core patterns are trusted, as in the embedded core load.
    let options = CompileOptions {
        trusted_patterns: true,
        ..CompileOptions::default()
    };
    let rules = RuleSet::from_sources(&plugin, sources, &options).expect("compile core");
    Engine::new(vec![rules], pinned_settings()).expect("build the engine")
}

/// An engine with only the diagram plugin, which holds the restatement rule
/// (`core:diagram.prose-restates-labels`).
fn diagram_engine() -> Engine {
    let plugin = PluginId::new(CORE_PLUGIN).expect("core is a valid pack id");
    let rules = diagram_rule_set(&plugin).expect("the shipped diagram pack loads");
    Engine::new(vec![rules], pinned_settings()).expect("build the engine")
}

/// The `bad` example of each lexical rule in `sources`: a rule whose `match.kind` is `tokens`,
/// `pattern` or `substitution`.
fn lexical_sentences(sources: &[(PathBuf, String)]) -> io::Result<Vec<String>> {
    let mut sentences = Vec::new();
    for (name, text) in sources {
        let category: Value = serde_json::from_str(text)
            .map_err(|e| io::Error::other(format!("{}: {e}", name.display())))?;
        let rules = category["rules"].as_array().map_or(&[][..], Vec::as_slice);
        for rule in rules {
            if !matches!(
                rule["match"]["kind"].as_str(),
                Some("tokens" | "pattern" | "substitution")
            ) {
                continue;
            }
            let examples = rule["examples"].as_array().map_or(&[][..], Vec::as_slice);
            sentences.extend(
                examples
                    .iter()
                    .filter_map(|example| example["bad"].as_str().map(str::to_owned)),
            );
        }
    }
    if sentences.is_empty() {
        return Err(io::Error::other("the core rules have no lexical examples"));
    }
    Ok(sentences)
}

/// The longest corpus document in the subset, in bytes. Larger ones would make the simulation
/// run of the benchmark take minutes.
const CORPUS_SUBSET_MAX_BYTES: u64 = 10_000;

/// The first committed document of each genre in `evals/manifest.json`, in path order, that is
/// at most [`CORPUS_SUBSET_MAX_BYTES`] long: the accuracy ratchet's corpus
/// (`crates/slopvac-engine/tests/it/accuracy.rs`) cut to one small document per genre.
fn read_corpus_subset() -> io::Result<Vec<(String, String)>> {
    let evals = repo_root().join("evals");
    let manifest: Value = serde_json::from_slice(&std::fs::read(evals.join("manifest.json"))?)
        .map_err(io::Error::other)?;
    let mut committed: Vec<(&str, &str, &str)> = manifest["documents"]
        .as_array()
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .filter(|d| d["committed"] == true && d["bytes"].as_u64() <= Some(CORPUS_SUBSET_MAX_BYTES))
        .filter_map(|d| Some((d["path"].as_str()?, d["genre"].as_str()?, d["id"].as_str()?)))
        .collect();
    committed.sort_unstable();
    let mut genres = std::collections::BTreeSet::new();
    let mut subset = Vec::new();
    for (path, genre, id) in committed {
        if genres.insert(genre) {
            subset.push((id.to_owned(), std::fs::read_to_string(evals.join(path))?));
        }
    }
    Ok(subset)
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

/// The paragraph of `diagram_restatement`: it names every label of [`LABELS`] and has five
/// inline code spans.
const RESTATING_PARAGRAPH: &str = "Requests reach the load balancer first, through `port`. The balancer forwards each request to the API gateway, which reads `route`. The gateway asks the auth service to check the `token`, and then the user database returns the `account` record for that user. Responses travel back through the same path to the `client` over the network connection.";

const LABELS: &str = "flowchart TD\n  A[Load Balancer] --> B[API Gateway]\n  B --> C[Auth Service]\n  C --> D[User Database]\n";

/// Lint a document of `paragraphs` paragraphs that each restate the labels of the diagram that
/// follows them, so every paragraph is a finding of the restatement check. The sizes show how
/// the check grows with the paragraph count.
#[divan::bench(args = [25, 100, 400], sample_count = 10)]
fn diagram_restatement(bencher: Bencher<'_, '_>, paragraphs: usize) {
    let engine = diagram_engine();
    let text = format!("{RESTATING_PARAGRAPH}\n\n```mermaid\n{LABELS}```\n\n").repeat(paragraphs);
    let findings = engine
        .lint(&Input::markdown("restatement.md", &text))
        .expect("lint the restating document")
        .findings
        .len();
    assert_eq!(findings, paragraphs, "every paragraph restates the labels");
    bencher.bench_local(|| {
        black_box(
            engine
                .lint(&Input::markdown("restatement.md", black_box(&text)))
                .expect("lint the restating document"),
        )
    });
}

/// Lint a text of the lexical rules' own `bad` examples, four to a paragraph, repeated `copies`
/// times: `tokens`, `pattern` and `substitution` rules all find a match. The copies give the
/// text two sizes.
#[divan::bench(args = [1, 2], sample_count = 10)]
fn lexical_rules(bencher: Bencher<'_, '_>, copies: usize) {
    let engine = core_engine(core_sources());
    let sentences = LEXICAL_SENTENCES.get().expect("main built the sentences");
    let once: String = sentences
        .chunks(4)
        .map(|chunk| chunk.join(" ") + "\n\n")
        .collect();
    let text = once.repeat(copies);
    bencher.bench_local(|| {
        black_box(
            engine
                .lint(&Input::markdown("lexical.md", black_box(&text)))
                .expect("lint the lexical text"),
        )
    });
}

/// Lint one line of `copies` repetitions of a `negative-inventory-core` match with no sentence
/// end, so every repetition is a finding on the same line (slopvac-8l4.23.229). The sizes show
/// how the lint grows with the matches on one line: the time should double with the copies.
#[divan::bench(args = [250, 500, 1_000], sample_count = 10)]
fn long_line_matches(bencher: Bencher<'_, '_>, copies: usize) {
    let engine = core_engine(core_sources());
    let text = format!("{}\n", "it does not pin it ".repeat(copies));
    let findings = engine
        .lint(&Input::markdown("long-line.md", &text))
        .expect("lint the long line")
        .findings
        .iter()
        .filter(|f| f.rule_id().as_str() == "core:ai-tells-structure.negative-inventory-core")
        .count();
    assert_eq!(findings, copies, "every repetition is a finding");
    bencher.bench_local(|| {
        black_box(
            engine
                .lint(&Input::markdown("long-line.md", black_box(&text)))
                .expect("lint the long line"),
        )
    });
}

/// Lint one committed document of each genre of the eval corpus, one after the other. The
/// documents are read before the timer, and the engine is the core plugin at the pinned settings.
#[divan::bench(sample_count = 10)]
fn accuracy_subset(bencher: Bencher<'_, '_>) {
    let engine = core_engine(core_sources());
    let documents = CORPUS_SUBSET.get().expect("main read the corpus subset");
    bencher.bench_local(|| {
        for (id, text) in documents {
            black_box(
                engine
                    .lint(&Input::new(id, black_box(text)))
                    .expect("lint a corpus document"),
            );
        }
    });
}
