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
use slopvac_model::PluginId;
use slopvac_rules::{CompileOptions, RuleSet};
use std::path::{Path, PathBuf};

/// An engine of one plugin `plugin`, category `id`, holding `rules`.
#[expect(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
fn plugin_engine(plugin: &str, id: &str, rules: &[serde_json::Value]) -> Engine {
    let set = RuleSet::from_sources(
        &PluginId::new(plugin).unwrap(),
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
        plugin_engine("core", "prose-craft", &[versions]),
        plugin_engine("acme", "cat", &[words]),
    ]
}

/// `source` with each Go or Rust comment written as one NUL, so two files compare equal when
/// only their comments differ. A string, a raw string and a Go rune are kept as they are; in
/// Rust (`nest`), a block comment nests, and a raw string (`r#"..."#`) and a char literal are
/// kept too, while a `'` that opens no char literal is a lifetime. The reader is a small one,
/// written apart from the reader the fix uses, so the two do not share a mistake.
fn strip_comments(source: &str, nest: bool) -> String {
    let b = source.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let after = b.get(i + 1).copied();
        if nest && let Some(end) = rust_literal_end(b, i) {
            out.extend_from_slice(&b[i..end]);
            i = end;
            continue;
        }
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

/// Where the Rust raw string or char literal that opens at `at` in `b` ends, if one does. A
/// raw string opens at an `r`, `br` or `cr` that no name character comes before; a char
/// literal is a `'` with one character, or an escape, before the next `'`.
fn rust_literal_end(b: &[u8], at: usize) -> Option<usize> {
    let name = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80;
    let name_before = |at: usize| at > 0 && name(b[at - 1]);
    // A `b` or `c` right before the `r` is a prefix unless a name character comes before it.
    let prefixed = name_before(at) && matches!(b[at - 1], b'b' | b'c');
    let after_name = name_before(at) && (!prefixed || name_before(at - 1));
    if b[at] == b'r' && !after_name {
        let hashes = b[at + 1..].iter().take_while(|&&c| c == b'#').count();
        if b.get(at + 1 + hashes) == Some(&b'"') {
            let close: Vec<u8> = std::iter::once(b'"')
                .chain(std::iter::repeat_n(b'#', hashes))
                .collect();
            let body = at + 2 + hashes;
            return Some(
                b[body..]
                    .windows(close.len())
                    .position(|w| w == close.as_slice())
                    .map_or(b.len(), |p| body + p + close.len()),
            );
        }
    }
    if b[at] != b'\'' {
        return None;
    }
    if b.get(at + 1) == Some(&b'\\') {
        let close = b[at + 2..].iter().skip(1).position(|&c| c == b'\'')?;
        return Some(at + 3 + close + 1);
    }
    let width = match b.get(at + 1)? {
        c if *c < 0x80 => 1,
        c if *c >= 0xF0 => 4,
        c if *c >= 0xE0 => 3,
        _ => 2,
    };
    (b.get(at + 1 + width) == Some(&b'\'')).then_some(at + 2 + width)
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

/// Add the Go and Rust files under `dir`, sorted, to `out`. A directory or entry that cannot
/// be read is an error that names its path, so a missing corpus fails and is not read as an
/// empty one.
fn sources(dir: &Path, out: &mut Vec<(PathBuf, Language)>) -> Result<(), String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut paths = entries
        .map(|e| e.map(|e| e.path()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    paths.sort();
    for path in paths {
        let name = path.to_string_lossy();
        if path.is_dir() {
            sources(&path, out)?;
        } else if name.ends_with(".go") || name.ends_with(".go.in") {
            out.push((path, Language::Go));
        } else if name.ends_with(".rs") || name.ends_with(".rs.in") {
            out.push((path, Language::Rust));
        }
    }
    Ok(())
}

/// The most fixes of the plugin rule checked in one file.
const PER_FILE: usize = 40;

/// How many offered fixes of each engine were checked, and a line for each file that could
/// not be read or linted and for each fix that a fix run of that fix alone refused or that
/// changed a byte outside the comments.
fn check(files: &[(PathBuf, Language)]) -> ([usize; 2], Vec<String>) {
    let engines = engines();
    let (mut checked, mut failed) = ([0, 0], Vec::new());
    for (path, language) in files {
        let source = match std::fs::read_to_string(path) {
            Ok(source) => source,
            Err(e) => {
                failed.push(format!("{}: read error {e}", path.display()));
                continue;
            }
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
/// file, adding a line to `failed` for a lint error and for each fix that does not apply
/// alone. Returns how many were checked.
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
    let mut alone = match engine.lint(&input) {
        Ok(doc) => doc,
        Err(e) => {
            failed.push(format!("{}: lint error {e}", path.display()));
            return 0;
        }
    };
    let offered: Vec<_> = std::mem::take(&mut alone.findings)
        .into_iter()
        .filter(|f| f.fix().is_some())
        .collect();
    let step = offered.len().div_ceil(most).max(1);
    let mut checked = 0;
    for finding in offered.into_iter().step_by(step) {
        checked += 1;
        let at = format!(
            "{}:{}:{} {}",
            path.display(),
            finding.start().line(),
            finding.start().column(),
            finding.rule_id()
        );
        alone.findings = vec![finding];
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

/// What one run of the invariant read and checked.
struct Checked {
    /// How many files were read, the fixtures among them.
    files: usize,
    /// How many offered fixes of the versions rule and of the plugin rule were checked.
    fixes: [usize; 2],
}

/// Check every offered fix in the Go and Rust files under `dirs`. Each directory must read
/// and hold at least one source file; a directory, file or lint error, and each fix that does
/// not apply alone or changes code, is a line of the error.
fn invariant(dirs: &[PathBuf]) -> Result<Checked, Vec<String>> {
    let mut files = Vec::new();
    for dir in dirs {
        let before = files.len();
        sources(dir, &mut files).map_err(|e| vec![e])?;
        if files.len() == before {
            return Err(vec![format!(
                "{}: no Go or Rust source file",
                dir.display()
            )]);
        }
    }
    // Each fix costs a fix run, so a corpus is checked on several threads.
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let chunk = files.len().div_ceil(threads).max(1);
    let (mut counts, mut failed) = ([0, 0], Vec::new());
    std::thread::scope(|scope| {
        let runs: Vec<_> = files
            .chunks(chunk)
            .map(|part| scope.spawn(move || check(part)))
            .collect();
        for run in runs {
            let (c, f) = run
                .join()
                .unwrap_or_else(|_| ([0, 0], vec!["a check panicked".into()]));
            counts[0] += c[0];
            counts[1] += c[1];
            failed.extend(f);
        }
    });
    if failed.is_empty() {
        Ok(Checked {
            files: files.len(),
            fixes: counts,
        })
    } else {
        Err(failed)
    }
}

#[test]
fn every_offered_comment_fix_applies_alone() {
    let fixtures =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/comment_fix_invariant");
    let mut dirs = vec![fixtures];
    dirs.extend(std::env::var_os("SLOPVAC_COMMENT_FIX_INVARIANT_DIR").map(PathBuf::from));
    let checked = invariant(&dirs).unwrap_or_else(|failed| panic!("{failed:#?}"));
    eprintln!(
        "comment fix invariant: {} files, offered fixes checked: {} of the versions rule, {} \
         of the plugin rule; none failed",
        checked.files, checked.fixes[0], checked.fixes[1]
    );
    assert!(
        checked.files >= 3,
        "the fixtures are read: {}",
        checked.files
    );
    assert!(
        checked.fixes[0] >= 5 && checked.fixes[1] >= 10,
        "the fixtures offer fixes: {:?}",
        checked.fixes
    );
}

/// A corpus directory that does not exist fails the invariant, naming the path, though the
/// fixtures alone would pass.
#[test]
fn a_missing_corpus_directory_fails_the_invariant() {
    let parent = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
    let missing = parent.path().join("missing");
    let fixtures =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/comment_fix_invariant");
    let failed = invariant(&[fixtures, missing.clone()])
        .err()
        .unwrap_or_else(|| panic!("a missing corpus passed"));
    let named = missing.display().to_string();
    assert!(failed.iter().any(|f| f.contains(&named)), "{failed:#?}");
}

/// A corpus directory that holds no Go or Rust file fails the invariant, naming the path.
#[test]
fn an_empty_corpus_directory_fails_the_invariant() {
    let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
    let failed = invariant(&[dir.path().to_path_buf()])
        .err()
        .unwrap_or_else(|| panic!("an empty corpus passed"));
    let named = dir.path().display().to_string();
    assert!(failed.iter().any(|f| f.contains(&named)), "{failed:#?}");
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
