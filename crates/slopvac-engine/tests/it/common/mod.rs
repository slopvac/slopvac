//! Builders shared by the engine tests.

#![allow(
    dead_code,
    unreachable_pub,
    missing_docs,
    reason = "test support: each test binary uses a subset of the helpers; test support: items are shared across test binaries; test crate: nothing public to document"
)]
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test support: a panic in a helper is a failed test, and the helpers are shared across test binaries"
)]

use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::{PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

use serde_json::{Value, json};
use slopvac_engine::rst::RstOptions;
use slopvac_engine::{CategoryDials, Engine, Input, Level, Settings};
use slopvac_model::{
    CategoryName, Document, GenreRef, GenreResult, GenreSource, NonEmptyString, PluginId, RuleId,
    Severity,
};
use slopvac_rules::{CompileOptions, RuleSet};
use slopvac_terms::Blocklist;

pub fn id(text: &str) -> RuleId {
    RuleId::new(text).unwrap()
}

/// A tokens rule `cat.<id>` with the given extra keys merged in.
pub fn tokens(id: &str, token: &str, extra: &Value) -> Value {
    rule(id, &json!({"kind": "tokens", "tokens": [token]}), extra)
}

pub fn rule(id: &str, matcher: &Value, extra: &Value) -> Value {
    let mut rule = json!({
        "id": id, "name": "n", "message": "Found {match}.", "severity": "warning",
        "match": matcher,
        "examples": [],
        "citation": {"source": "s"}
    });
    rule.as_object_mut().unwrap().remove("examples");
    for (k, v) in extra.as_object().into_iter().flatten() {
        rule[k] = v.clone();
    }
    rule
}

pub fn category(id: &str, rules: &[Value]) -> (PathBuf, String) {
    let doc = json!({
        "schema_version": 3, "id": id, "title": "t", "description": "d", "rules": rules
    });
    (PathBuf::from(format!("{id}.json")), doc.to_string())
}

pub fn ruleset(files: Vec<(PathBuf, String)>) -> RuleSet {
    RuleSet::from_sources(
        &PluginId::new("core").unwrap(),
        files,
        &CompileOptions::default(),
    )
    .unwrap_or_else(|e| panic!("{e}"))
}

pub fn settings() -> Settings {
    Settings::new(
        NonEmptyString::new("normal").unwrap(),
        GenreResult {
            id: GenreRef::new("reference").unwrap(),
            source: GenreSource::Default,
            reasons: Vec::new(),
        },
    )
}

/// An engine over one category `cat` holding `rules`.
pub fn engine(rules: &[Value]) -> Engine {
    Engine::new(vec![ruleset(vec![category("cat", rules)])], settings()).unwrap()
}

/// `(rule id, line, column)` of each finding, in report order.
pub fn places(doc: &Document) -> Vec<(String, usize, usize)> {
    doc.findings
        .iter()
        .map(|f| {
            (
                f.rule_id().to_string(),
                f.start().line(),
                f.start().column(),
            )
        })
        .collect()
}

/// The matched text of each finding that is not a directive error.
pub fn matched(doc: &Document) -> Vec<&str> {
    doc.findings
        .iter()
        .filter(|f| !f.rule_id().as_str().contains("meta."))
        .map(slopvac_model::Finding::matched_text)
        .collect()
}

/// A directory allocated for this caller alone, under the cargo test tmp directory.
///
/// `cargo nextest` runs every test in its own process, so two processes must never share
/// a directory. `tempfile` picks a unique name. The caller holds the guard until its test
/// ends, and dropping it deletes the directory and the scripts in it.
pub fn private_dir(prefix: &str) -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix(&format!("{prefix}-"))
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .unwrap()
}

/// Serializes the writing of fixture scripts against the launching of child processes.
///
/// A script that is still open for writing when another thread forks leaves a writable
/// descriptor in the child until it reaches `exec`. Executing that script meanwhile fails
/// with ETXTBSY ("Text file busy"). `cargo test` runs the tests of one binary on threads of
/// one process, so this happens under parallel runs; `cargo nextest` isolates tests in
/// processes and never shows it. The `rst_engine` and `rst_fake` binaries and [`wrapped_rst_of`] use this lock. Writers hold [`script_writing`] from creating a script
/// until it is closed and chmod-ed. Anything that launches an interpreter holds
/// [`process_launching`], which readers share, so launches run in parallel.
static SCRIPT_LOCK: RwLock<()> = RwLock::new(());

/// Held while fixture scripts are created, until the last one is closed.
pub fn script_writing() -> RwLockWriteGuard<'static, ()> {
    SCRIPT_LOCK.write().unwrap_or_else(PoisonError::into_inner)
}

/// Held while a test may launch a child process. Do not take it while holding
/// [`script_writing`] on the same thread, or while already holding it.
pub fn process_launching() -> RwLockReadGuard<'static, ()> {
    SCRIPT_LOCK.read().unwrap_or_else(PoisonError::into_inner)
}

pub fn root() -> PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

pub fn read_json(path: &std::path::Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn level(name: &str) -> Level {
    match name {
        "error" => Level::On(Severity::Error),
        "warning" => Level::On(Severity::Warning),
        "suggestion" => Level::On(Severity::Suggestion),
        "off" => Level::Off,
        other => panic!("unknown level {other}"),
    }
}

/// The rule that the converted 2.x data still writes as a pattern. Rust runs it as the native
/// `capitalization` kind, so its findings check that kind against the 2.x pattern.
pub const TITLE_CASE: &str = "title-case-heading";

fn core_sources() -> Vec<(PathBuf, String)> {
    let core = root().join("crates/slopvac-plugin-loader/core/categories");
    let mut files: Vec<PathBuf> = std::fs::read_dir(core)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    files.sort();
    let mut swapped = 0;
    let sources = files
        .into_iter()
        .map(|path| {
            let mut doc = read_json(&path);
            for rule in doc["rules"].as_array_mut().into_iter().flatten() {
                if rule["id"] == TITLE_CASE {
                    rule["match"] = json!({"kind": "capitalization", "style": "sentence"});
                    swapped += 1;
                }
            }
            (path, doc.to_string())
        })
        .collect();
    assert_eq!(swapped, 1, "{TITLE_CASE} is one rule of the core data");
    sources
}

/// The engine for one profile: the category dials and rule levels of `core:legacy-<profile>`
/// and the thresholds of the profile, both from the profile mapping contract.
pub fn legacy_engine(profile: &str) -> Engine {
    Engine::new(vec![core_set()], legacy_settings(profile)).unwrap()
}

/// The engine for a 2.x config that sets a word blocklist: the legacy style, then its
/// vocabulary companion `core:legacy-<profile>-vocabulary`, which is what `slopvac migrate
/// --preserve-behavior` lists when a blocklist moves. The legacy style leaves the vocabulary
/// rules off.
pub fn legacy_engine_with_blocklist(profile: &str, blocklist: &Blocklist) -> Engine {
    let mut settings = legacy_settings(profile);
    let companion: toml::Table = std::fs::read_to_string(root().join(format!(
        "docs/contract/compat/profiles/legacy-{profile}-vocabulary.toml"
    )))
    .unwrap()
    .parse()
    .unwrap();
    for (id, value) in companion["rules"].as_table().unwrap() {
        settings.rule_levels.insert(
            RuleId::new(format!("core:{id}")).unwrap(),
            level(value.as_str().unwrap()),
        );
    }
    Engine::new(vec![core_set()], settings)
        .unwrap()
        .with_blocklist(blocklist)
        .unwrap()
}

/// The core data with the title-case swap, as the engine reads it.
pub fn core_set() -> RuleSet {
    RuleSet::from_sources(
        &PluginId::new("core").unwrap(),
        core_sources(),
        // The core patterns are trusted and match on the JIT, as in the embedded core load.
        &CompileOptions {
            trusted_patterns: true,
            jit: true,
            ..CompileOptions::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"))
}

/// The matched text and level of each finding of the rule `rule` on `markdown`.
pub fn rule_matches(engine: &Engine, rule: &str, markdown: &str) -> Vec<(String, Severity)> {
    engine
        .lint(&Input::markdown("a.md", markdown))
        .unwrap()
        .findings
        .iter()
        .filter(|f| f.rule_id().as_str() == rule)
        .map(|f| (f.matched_text().to_owned(), f.severity()))
        .collect()
}

/// The shipped core category `category` with only the rule `id` left in it, compiled as the
/// embedded core load compiles it.
pub fn shipped_rule(category: &str, id: &str) -> RuleSet {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../slopvac-plugin-loader/core/categories")
        .join(format!("{category}.json"));
    let mut data: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    data["rules"]
        .as_array_mut()
        .unwrap()
        .retain(|r| r["id"] == id);
    assert_eq!(
        data["rules"].as_array().unwrap().len(),
        1,
        "{category}.{id}"
    );
    RuleSet::from_sources(
        &PluginId::new("core").unwrap(),
        vec![(PathBuf::from(format!("{category}.json")), data.to_string())],
        &CompileOptions {
            trusted_patterns: true,
            jit: true,
            ..CompileOptions::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"))
}

/// The settings of `core:legacy-<profile>` and the profile thresholds.
pub fn legacy_settings(profile: &str) -> Settings {
    let mut settings = Settings::new(
        NonEmptyString::new(profile).unwrap(),
        GenreResult {
            id: GenreRef::new("reference").unwrap(),
            source: GenreSource::Default,
            reasons: Vec::new(),
        },
    );
    let profiles = root().join("docs/contract/compat/profiles");
    let style: toml::Table =
        std::fs::read_to_string(profiles.join(format!("legacy-{profile}.toml")))
            .unwrap()
            .parse()
            .unwrap();
    for (name, dials) in style["categories"].as_table().unwrap() {
        settings.categories.insert(
            CategoryName::new(name).unwrap(),
            CategoryDials::default()
                .with_level(Some(level(dials["severity"].as_str().unwrap())))
                .with_weight(dials.get("weight").and_then(toml::Value::as_float))
                .with_max_per_100_words(
                    dials
                        .get("max_per_100_words")
                        .and_then(toml::Value::as_float),
                ),
        );
    }
    for (id, value) in style["rules"].as_table().unwrap() {
        settings.rule_levels.insert(
            RuleId::new(format!("core:{id}")).unwrap(),
            level(value.as_str().unwrap()),
        );
    }
    let mapping = read_json(&profiles.join("mapping.json"));
    let t = &mapping["profiles"][profile]["thresholds"];
    let count = |k: &str| t[k].as_u64().map(|n| usize::try_from(n).unwrap());
    settings.thresholds.max_errors = count("max_errors");
    settings.thresholds.max_warnings = count("max_warnings");
    settings.thresholds.max_unicode_dashes = count("max_unicode_dashes");
    settings.thresholds.max_total_per_100_words = t["max_total_per_100_words"].as_f64();
    settings.thresholds.min_score = t["min_score"].as_f64();
    settings
}

/// An engine over the one category file `category` with `settings`.
pub fn engine_with(category: &Value, settings: Settings) -> Engine {
    let files = vec![(PathBuf::from("cat.json"), category.to_string())];
    Engine::new(vec![ruleset(files)], settings).unwrap()
}

/// Run `f` on a worker thread and return its result, failing the test when it blocks.
///
/// - The worker ends early without a result (a panic): join at once and re-raise its panic.
/// - Five seconds pass with no result: open the FIFO's write end without blocking, which wakes a
///   reader stuck in `open`. `ENXIO` means no reader is waiting, so there is nothing to wake.
///   Then wait once more, join the worker and fail; a worker that is still stuck is left behind,
///   so recovery never hangs.
pub fn within_timeout<T: Send + 'static>(
    fifo: &std::path::Path,
    f: impl FnOnce() -> T + Send + 'static,
) -> T {
    use std::os::unix::fs::OpenOptionsExt;
    use std::sync::mpsc::{self, RecvTimeoutError};
    use std::time::Duration;

    const O_NONBLOCK: i32 = if cfg!(target_os = "linux") {
        0o4000
    } else {
        0x4
    };
    const LIMIT: Duration = Duration::from_secs(5);

    let (tx, rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    match rx.recv_timeout(LIMIT) {
        Ok(value) => {
            worker.join().expect("the worker finished");
            value
        }
        Err(RecvTimeoutError::Disconnected) => match worker.join() {
            Err(panic) => std::panic::resume_unwind(panic),
            Ok(()) => panic!("the worker ended without a result"),
        },
        Err(RecvTimeoutError::Timeout) => {
            let _writer = std::fs::OpenOptions::new()
                .write(true)
                .custom_flags(O_NONBLOCK)
                .open(fifo);
            match rx.recv_timeout(LIMIT) {
                Ok(_) | Err(RecvTimeoutError::Disconnected) => {
                    let _ = worker.join();
                    panic!("the read blocked on a FIFO until it was woken");
                }
                Err(RecvTimeoutError::Timeout) => panic!("the read blocked on a FIFO"),
            }
        }
    }
}

/// The table: a left cell of `lines` lines that each read `Must go.`, and `x` beside the first.
/// An RST grid table with a left cell of `lines` lines that each read `Must go.`, and `x`
/// beside the first line.
pub fn wrapped_table(lines: usize) -> String {
    wrapped_table_of(&vec!["Must go."; lines], 11)
}

/// The table with `left` on the lines of its left cell, each padded to `width` characters.
pub fn wrapped_table_of(left: &[&str], width: usize) -> String {
    let border = format!("+{}+{}+\n", "-".repeat(width + 1), "-".repeat(5));
    let mut source = border.clone();
    for (line, text) in left.iter().enumerate() {
        let right = if line == 0 { "x" } else { " " };
        writeln!(source, "| {text:<width$}| {right}   |").unwrap();
    }
    source.push_str(&border);
    source
}

/// The driver output for the table.
fn wrapped_driver_output(left: &[&str]) -> String {
    let lines = left.len();
    let left = left.join("\\n").replace('\u{1f}', "\\u001f");
    let cell = |end: usize, column: usize, text: &str| {
        format!(
            r#"{{"tag":"paragraph","start":2,"end":{end},"containers":[],"cell":[0,{column},1],"pieces":[{{"k":"t","t":"{text}"}}]}}"#
        )
    };
    format!(
        r#"{{"docutils":"0.21.2","nodes":[{{"tag":"table","table":true,"start":1,"end":{},"containers":[]}},{},{}]}}"#,
        lines + 2,
        cell(lines + 1, 0, &left),
        cell(2, 1, "x"),
    )
}

/// RST options whose interpreter prints the driver output for [`wrapped_table`]. Both cells
/// are paragraphs, and the left one wraps over `lines` lines.
#[cfg(unix)]
pub fn wrapped_rst(lines: usize) -> (slopvac_engine::rst::RstOptions, WrappedDir) {
    wrapped_rst_of(&vec!["Must go."; lines])
}

/// The directory that holds a wrapped interpreter, and the read side of the script lock.
/// Dropping it deletes the directory and releases the lock. A thread keeps one live at a
/// time, as it does a `Fakes` in `rst_engine`.
#[cfg(unix)]
pub struct WrappedDir {
    _launching: RwLockReadGuard<'static, ()>,
    _dir: tempfile::TempDir,
}

/// RST options whose interpreter prints the driver output for [`wrapped_table_of`], and the
/// guard of the directory that holds it. The guard also holds [`process_launching`], so the
/// caller keeps it until the lint is done.
#[cfg(unix)]
pub fn wrapped_rst_of(left: &[&str]) -> (slopvac_engine::rst::RstOptions, WrappedDir) {
    use std::os::unix::fs::PermissionsExt as _;
    let lines = left.len();
    let dir = private_dir("rst-split");
    let json_path = dir.path().join(format!("wrapped-{lines}.json"));
    let python = dir.path().join(format!("wrapped-python-{lines}"));
    {
        let _writing = script_writing();
        std::fs::write(&json_path, wrapped_driver_output(left)).unwrap();
        std::fs::write(
            &python,
            format!("#!/bin/sh\ncat >/dev/null\ncat '{}'\n", json_path.display()),
        )
        .unwrap();
        std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut options = slopvac_engine::rst::RstOptions::default();
    options.interpreter = Some(python);
    let guard = WrappedDir {
        _launching: process_launching(),
        _dir: dir,
    };
    (options, guard)
}

/// A paragraph of `sentences` copies of `sentence`.
pub fn paragraph(sentence: &str, sentences: usize) -> String {
    format!("{}\n", vec![sentence; sentences].join(" "))
}

/// A table of `rows` rows of `columns` cells that each read `cell`, with its header.
pub fn table(rows: usize, columns: usize, cell: &str) -> String {
    let row = format!("{}|\n", format!("|{cell}").repeat(columns));
    let rule = format!("{}|\n", "|-".repeat(columns));
    format!("{row}{rule}{}", row.repeat(rows))
}

/// 150000 requirements of 8 bytes: a tag for every 9 bytes, over the one for every 64 that
/// the tag ceiling allows. Returns the text and the ceiling.
pub fn over_the_tag_ceiling() -> (String, usize) {
    let source = paragraph("It must.", 150_000);
    let limit = source.len() / 64 + 65_536;
    (source, limit)
}

/// 300000 sentences of 3 bytes: over one sentence for every 8 bytes plus 65,536. Returns the
/// text and that budget.
pub fn over_the_sentence_budget() -> (String, usize) {
    let source = paragraph("Go.", 300_000);
    let limit = source.len() / 8 + 65_536;
    (source, limit)
}

/// 300100 table cells that each read `cell`, which holds one or two bytes: over one cell for
/// every 4 bytes plus 65,536. Returns the text and that budget.
pub fn over_the_cell_budget(cell: &str) -> (String, usize) {
    assert!(cell.len() <= 2, "{cell:?} would not fill the cell budget");
    let source = table(3_000, 100, cell);
    let limit = source.len() / 4 + 65_536;
    (source, limit)
}

/// `kinds` taggers, each tagging a table cell that holds `Must` with a kind of its own.
pub fn cell_taggers(kinds: usize) -> slopvac_context::TagRegistry {
    let mut registry = slopvac_context::TagRegistry::new();
    for i in 0..kinds {
        let yaml = format!(
            "schema_version: 3\nid: t{i}\ntag: k{i}\nunit: table-cell\nmatch:\n  - pattern: 'Must'\n"
        );
        let tagger = slopvac_context::TaggerSpec::from_yaml(&yaml)
            .unwrap()
            .compile()
            .unwrap();
        registry.register(Box::new(tagger)).unwrap();
    }
    registry
}

/// Options for the interpreter on `PATH`, when it imports docutils.
///
/// Without one the test returns early after a note, unless `SLOPVAC_RST_LIVE` is set. CI sets
/// it, so a missing docutils fails the run instead of skipping every live test.
#[allow(
    clippy::print_stderr,
    reason = "test support: it prints the reason for a skip to the test log"
)]
pub fn live_rst_options() -> Option<RstOptions> {
    let mut options = RstOptions::default();
    // The repository is the project: an interpreter inside it is never used.
    options.project_roots = vec![PathBuf::from(env!("CARGO_MANIFEST_DIR"))];
    if let Err(error) = slopvac_engine::rst::RstAdapter::new(options.clone()).interpreter() {
        assert!(
            std::env::var_os("SLOPVAC_RST_LIVE").is_none(),
            "SLOPVAC_RST_LIVE is set but there is no usable docutils: {error}"
        );
        eprintln!("skipped: {error}");
        return None;
    }
    Some(options)
}
