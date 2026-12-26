//! Every comment fix a report offers applies alone: a fix run of that one fix takes it, and
//! the file keeps every byte outside its comments.
//!
//! The test reads the Go and Rust files under `tests/fixtures/comment_fix_invariant`, and
//! every `.go` and `.rs` file under the directory that `SLOPVAC_COMMENT_FIX_INVARIANT_DIR`
//! names when it is set, so the same check runs over a large corpus:
//!
//! ```text
//! SLOPVAC_COMMENT_FIX_INVARIANT_DIR=<dir> cargo nextest run -p slopvac-engine \
//!     --no-capture -E 'test(every_offered_comment_fix_applies_alone)'
//! ```

use crate::common::{self, category, rule, settings};
use serde_json::json;
use slopvac_comments::Language;
use slopvac_engine::{Engine, Input, fix_document};
use slopvac_model::PackId;
use slopvac_rules::{CompileOptions, RuleSet};
use std::path::{Path, PathBuf};

/// An engine of one pack `pack`, category `id`, holding `rules`.
#[expect(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
fn pack_engine(pack: &str, id: &str, rules: &[serde_json::Value]) -> Engine {
    let set = RuleSet::from_sources(
        &PackId::new(pack).unwrap(),
        vec![category(id, rules)],
        &CompileOptions::default(),
    )
    .unwrap();
    Engine::new(vec![set], settings()).unwrap()
}

/// The shipped `core:prose-craft.versions` rule, and a plugin rule that rewrites common
/// words, deletes `very` and writes over the first word of many comments.
#[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
fn engines() -> Vec<Engine> {
    let doc = common::read_json(
        &common::root().join("crates/slopvac-plugin-loader/core/categories/prose-craft.json"),
    );
    let versions = doc["rules"]
        .as_array()
        .expect("prose-craft.json lists rules")
        .iter()
        .find(|r| r["id"] == "versions")
        .expect("prose-craft.json has the versions rule")
        .clone();
    let words = rule(
        "words",
        &json!({"kind": "substitution", "substitutions": {
            "the": "a", "The": "A", "is": "was", "of": "from", "and": "or", "it": "that",
            "to": "into", "this": "that", "This": "That", "code": "text", "value": "number",
            "line": "row", "very": "", "file": "record", "returns": "gives",
            "Returns": "Gives", "a": "one", "in": "within"
        }}),
        &json!({}),
    );
    vec![
        pack_engine("core", "prose-craft", &[versions]),
        pack_engine("acme", "cat", &[words]),
    ]
}

/// `source` with each Go or Rust comment written as one NUL, so two files compare equal when
/// only their comments differ. A string, a raw string and a Go rune are kept as they are; a
/// block comment nests only in Rust (`nest`). The reader is a small one: a Rust raw string
/// with a `#` is read as a plain string.
fn strip_comments(source: &str, nest: bool) -> String {
    let b = source.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let after = b.get(i + 1).copied();
        i = match (b[i], after) {
            (b'/', Some(b'/')) => {
                out.push(0);
                b[i..]
                    .iter()
                    .position(|&c| c == b'\n')
                    .map_or(b.len(), |at| i + at)
            }
            (b'/', Some(b'*')) => {
                out.push(0);
                block_end(b, i, nest)
            }
            (b'"' | b'`', _) => quoted_end(b, i, &mut out),
            (b'\'', _) if !nest => quoted_end(b, i, &mut out),
            (c, _) => {
                out.push(c);
                i + 1
            }
        };
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Where the block comment that opens at `at` in `b` ends; it nests when `nest` says so.
fn block_end(b: &[u8], at: usize, nest: bool) -> usize {
    let (mut i, mut depth) = (at, 0);
    while i < b.len() {
        let pair = (b[i], b.get(i + 1).copied());
        if pair == (b'/', Some(b'*')) && (nest || depth == 0) {
            depth += 1;
            i += 2;
        } else if pair == (b'*', Some(b'/')) {
            depth -= 1;
            i += 2;
            if depth == 0 {
                return i;
            }
        } else {
            i += 1;
        }
    }
    i
}

/// Copy the string, raw string or rune that opens at `at` in `b` to `out`, and return where
/// it ends. A backslash escapes the next byte except in a raw string.
fn quoted_end(b: &[u8], at: usize, out: &mut Vec<u8>) -> usize {
    let q = b[at];
    out.push(q);
    let mut i = at + 1;
    while let Some(&c) = b.get(i) {
        out.push(c);
        i += 1;
        if c == q {
            break;
        }
        if c == b'\\'
            && q != b'`'
            && let Some(&e) = b.get(i)
        {
            out.push(e);
            i += 1;
        }
    }
    i
}

/// The Go and Rust files under `dir`, sorted.
fn sources(dir: &Path, out: &mut Vec<(PathBuf, Language)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        let name = path.to_string_lossy();
        if path.is_dir() {
            sources(&path, out);
        } else if name.ends_with(".go") || name.ends_with(".go.in") {
            out.push((path, Language::Go));
        } else if name.ends_with(".rs") || name.ends_with(".rs.in") {
            out.push((path, Language::Rust));
        }
    }
}

/// The most fixes of the plugin rule checked in one file.
const PER_FILE: usize = 40;

/// How many offered fixes of each engine were checked, and a line for each one that a fix
/// run of that fix alone refused or that changed a byte outside the comments.
fn check(files: &[(PathBuf, Language)]) -> ([usize; 2], Vec<String>) {
    let engines = engines();
    let (mut checked, mut failed) = ([0, 0], Vec::new());
    for (path, language) in files {
        let Ok(source) = std::fs::read_to_string(path) else {
            continue;
        };
        for (at, engine) in engines.iter().enumerate() {
            // Each fix costs a fix run, so the plugin rule, which matches common words, is
            // checked on at most `PER_FILE` fixes of a file, spread over it.
            let most = if at == 0 { usize::MAX } else { PER_FILE };
            checked[at] += check_file(engine, path, &source, *language, most, &mut failed);
        }
    }
    (checked, failed)
}

/// Check at most about `most` of the fixes that `engine` offers in `source`, spread over the
/// file, adding a line to `failed` for each one that does not apply alone. Returns how many
/// were checked.
fn check_file(
    engine: &Engine,
    path: &Path,
    source: &str,
    language: Language,
    most: usize,
    failed: &mut Vec<String>,
) -> usize {
    let input = Input::comments("f", source, language);
    let nest = language == Language::Rust;
    let code = strip_comments(source, nest);
    let Ok(doc) = engine.lint(&input) else {
        return 0;
    };
    let offered: Vec<_> = doc.findings.iter().filter(|f| f.fix().is_some()).collect();
    let step = offered.len().div_ceil(most).max(1);
    let mut checked = 0;
    for finding in offered.into_iter().step_by(step) {
        checked += 1;
        let mut alone = doc.clone();
        alone.findings = vec![finding.clone()];
        let at = format!(
            "{}:{}:{} {}",
            path.display(),
            finding.start().line(),
            finding.start().column(),
            finding.rule_id()
        );
        match fix_document(engine, &input, &alone, None) {
            Ok(report) if report.applied == 1 && report.skipped.is_empty() => {
                if strip_comments(&report.text, nest) != code {
                    failed.push(format!("{at}: changed code"));
                }
            }
            Ok(report) => failed.push(format!("{at}: refused {:?}", report.skipped)),
            Err(e) => failed.push(format!("{at}: error {e}")),
        }
    }
    checked
}

#[test]
fn every_offered_comment_fix_applies_alone() {
    let mut files = Vec::new();
    sources(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/comment_fix_invariant"),
        &mut files,
    );
    let fixtures = files.len();
    if let Some(dir) = std::env::var_os("SLOPVAC_COMMENT_FIX_INVARIANT_DIR") {
        sources(Path::new(&dir), &mut files);
    }
    // Each fix costs a fix run, so a corpus is checked on several threads.
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let chunk = files.len().div_ceil(threads).max(1);
    let (mut checked, mut failed) = ([0, 0], Vec::new());
    std::thread::scope(|scope| {
        let runs: Vec<_> = files
            .chunks(chunk)
            .map(|part| scope.spawn(move || check(part)))
            .collect();
        for run in runs {
            let (c, f) = run
                .join()
                .unwrap_or_else(|_| ([0, 0], vec!["a check panicked".into()]));
            checked[0] += c[0];
            checked[1] += c[1];
            failed.extend(f);
        }
    });
    eprintln!(
        "comment fix invariant: {} files ({fixtures} fixtures), offered fixes checked: {} of \
         the versions rule, {} of the plugin rule; {} refused or changed code",
        files.len(),
        checked[0],
        checked[1],
        failed.len()
    );
    assert!(fixtures >= 3, "the fixtures are read: {fixtures}");
    assert!(
        checked[0] >= 5 && checked[1] >= 10,
        "the fixtures offer fixes: {checked:?}"
    );
    assert!(failed.is_empty(), "{failed:#?}");
}

/// The comment reader of the invariant keeps code and strings and folds each comment.
#[test]
fn the_invariant_strips_comments_and_keeps_strings() {
    assert_eq!(
        strip_comments("a // b\nc /* d /* e */ f */ g \"// h\" `/* i */`\n", true),
        "a \0\nc \0 g \"// h\" `/* i */`\n"
    );
    assert_eq!(
        strip_comments("a /* b /* c */ d '\"' \"\\\"//\" // e\n", false),
        "a \0 d '\"' \"\\\"//\" \0\n"
    );
}
