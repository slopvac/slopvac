//! The engine against the golden suite (`tests/golden/v3`, slopvac-8l4.2.7).
//!
//! The suite records what the Python 2.x reference reports for each input at each profile,
//! reduced to one projection (`scripts/contract/golden.py`). This test lints the same inputs
//! with the same profile and the `core:legacy-<profile>` style that the parity mode runs, and
//! compares the projection fact by fact. `golden-divergences.json` records, for each run that
//! differs, the exact difference: the golden findings Rust misses, the findings it adds, the
//! findings whose end, message, AI signal or replacement differ, and the values Rust reports
//! for the document facts that differ. A run passes only when its difference equals the
//! record, so an unrecorded difference and a recorded one that no longer occurs both fail.
//! `record` (ignored by default) rewrites the record from the engine; the reasons are written
//! by hand, one for each input.
//!
//! Inputs that the engine cannot lint yet are in `SKIPPED`, each with the bead that owns it.
//! The run summary and process exit status of a group belong to the CLI, which builds them.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![allow(
    clippy::print_stderr,
    clippy::print_stdout,
    reason = "test code: it prints diagnostics to the test log"
)]
#![allow(
    clippy::allow_attributes_without_reason,
    reason = "TEMPORARY: burn-down in slopvac-8l4.3.50"
)]
#![allow(
    missing_docs,
    clippy::assert_is_empty,
    clippy::cloned_ref_to_slice_refs
)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

mod common;

use common::{core_set, legacy_engine, legacy_settings, read_json, root};

use frontmatter_spans::{LineCol, LineIndex};
use rstest::rstest;
use serde_json::{Value, json};
use slopvac_comments::Language;
use slopvac_engine::locale::spelling_rules;
use slopvac_engine::rst::{RstAdapter, RstOptions};
use slopvac_engine::{Engine, Input, Level};
use slopvac_model::{Document, PackId};
use slopvac_rules::{CompileOptions, MatchKind};

const PROFILES: [&str; 3] = ["strict", "normal", "relaxed"];

/// Inputs that no engine entry point reads yet: input id, the owning bead and why.
const SKIPPED: [(&str, &str, &str); 0] = [];

/// The repository is the project: an interpreter inside it is never used.
fn rst_options() -> RstOptions {
    let mut options = RstOptions::default();
    options.project_roots = vec![root()];
    options
}

/// The engine for one golden profile, set up as the 2.x reference ran: the golden runs use an
/// empty config, so the project locale is the default (`en-US`, no `locale.allow`) and 2.x
/// generated the spelling rule from it (`inject_locale_rule`). `core` ships no blocklist and
/// the empty config sets none, so 2.x runs no vocabulary rule.
fn golden_engine(profile: &str) -> Engine {
    let base = core_set();
    let locale = spelling_rules(
        &PackId::new("core").unwrap(),
        &base,
        slopvac_engine::locale::Locale::default_locale().tag(),
        &[],
        &CompileOptions::default(),
    )
    .unwrap()
    .expect("the default locale checks spelling");
    // The generated set comes after the core data: it replaces any `spelling` rule there.
    // 2.x compiles no vocabulary rule without a blocklist and says nothing about it. The
    // engine has no such silent state: a vocabulary rule that is on reports a notice. Turning
    // the rules off is the same configuration, so the golden's empty `unchecked` list holds.
    let mut settings = legacy_settings(profile);
    for rule in base.rules().filter(|r| r.kind() == MatchKind::Vocabulary) {
        settings.rule_levels.insert(rule.id().clone(), Level::Off);
    }
    Engine::new(vec![base, locale], settings).unwrap()
}

struct Entry {
    id: String,
    tier: String,
    path: PathBuf,
    language: String,
}

fn inputs() -> Vec<Entry> {
    let inputs: toml::Table = std::fs::read_to_string(root().join("tests/golden/v3/inputs.toml"))
        .unwrap()
        .parse()
        .unwrap();
    inputs["input"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            let text = |k: &str| i[k].as_str().unwrap().to_owned();
            Entry {
                id: text("id"),
                tier: text("tier"),
                path: root().join(text("path")),
                language: text("language"),
            }
        })
        .collect()
}

fn skipped(id: &str) -> bool {
    SKIPPED.iter().any(|(s, _, _)| *s == id)
}

/// The engine's report for one input in the shape of the golden document.
fn lint(engine: &Engine, entry: &Entry) -> Option<Value> {
    // The runner stages every Markdown input as `.md`; the corpus files end in `.corpus`.
    let staged = format!("{}.md", entry.id);
    let name = if entry.tier == "corpus" {
        staged.as_str()
    } else {
        entry.path.file_name().unwrap().to_str().unwrap()
    };
    let text = std::fs::read_to_string(&entry.path).unwrap();
    let input = match entry.language.as_str() {
        "markdown" => Input::markdown(name, &text),
        "mdx" => Input::mdx(name, &text),
        "html" => Input::html(name, &text),
        "rst" => {
            // RST needs docutils. CI sets the variable, so a missing interpreter fails there.
            if let Err(error) = RstAdapter::new(rst_options()).interpreter() {
                assert!(
                    std::env::var_os("SLOPVAC_RST_LIVE").is_none(),
                    "SLOPVAC_RST_LIVE is set but there is no usable docutils: {error}"
                );
                eprintln!("skipped {}: {error}", entry.id);
                return None;
            }
            Input::rst(name, &text)
        }
        // A source file whose comments are the prose (`--mode code-comments`).
        other => match Language::from_name(other) {
            Some(language) => Input::comments(name, &text, language),
            None => panic!("{}: no entry point for {other}", entry.id),
        },
    };
    Some(project(
        &engine
            .lint(&input)
            .unwrap_or_else(|e| panic!("{}: {e}", entry.id)),
        &text,
    ))
}

/// The byte offset of a 1-based `line` and `column`. `LineIndex` owns the coordinate rules
/// (a leading BOM is not a column), so the offset is the char boundary it maps to that
/// position. The BOM bytes all clamp to 1:1, so the last match is the one after the BOM.
fn point_offset(text: &str, line: usize, column: usize) -> usize {
    let index = LineIndex::new(text);
    let want = LineCol { line, column };
    text.char_indices()
        .map(|(at, _)| at)
        .chain([text.len()])
        .rfind(|&at| index.line_col(at) == want)
        .unwrap_or_else(|| panic!("no offset in the text is at {line}:{column}"))
}

/// Reduce a document to the golden projection (`project_document`).
fn project(doc: &Document, text: &str) -> Value {
    project_value(serde_json::to_value(doc).unwrap(), text)
}

/// [`project`] over the serialized document.
fn project_value(mut value: Value, text: &str) -> Value {
    for f in value["findings"].as_array_mut().unwrap() {
        let object = f.as_object_mut().unwrap();
        // A finding without a range (a metric) is a point: the golden records the byte offset
        // of its line and column as both ends.
        if !object.contains_key("span") {
            let (line, column) = (
                usize::try_from(object["line"].as_u64().unwrap()).unwrap(),
                usize::try_from(object["column"].as_u64().unwrap()).unwrap(),
            );
            let offset = point_offset(text, line, column);
            object.insert("span".into(), json!({"start": offset, "end": offset}));
            object.insert("end_line".into(), object["line"].clone());
            object.insert("end_column".into(), object["column"].clone());
        }
        let replacement = object
            .get("fix")
            .and_then(|fix| fix["edits"].as_array())
            .map(|edits| {
                assert_eq!(edits.len(), 1, "a multi-edit fix has no 2.x replacement");
                edits[0]["text"].clone()
            });
        object.insert("replacement".into(), replacement.unwrap_or(Value::Null));
    }
    value
}

fn field<'a>(f: &'a Value, key: &str) -> &'a Value {
    f.get(key).unwrap_or(&Value::Null)
}

fn s(f: &Value, key: &str) -> String {
    field(f, key).to_string()
}

/// The identity of a finding: what it reports and where it starts. Its other facts are
/// compared once two findings share an identity.
fn identity(f: &Value) -> Value {
    json!({
        "rule_id": field(f, "rule_id"),
        "category": field(f, "category"),
        "severity": field(f, "severity"),
        "line": field(f, "line"),
        "column": field(f, "column"),
        "matched_text": field(f, "matched_text"),
    })
}

/// The facts of a finding other than its identity, each a class of the agreement table.
const ATTRIBUTES: [(&str, &[&str]); 4] = [
    ("end", &["end_line", "end_column", "span"]),
    ("message", &["message"]),
    ("ai_signal", &["ai_signal"]),
    ("replacement", &["replacement"]),
];

/// The scalar facts of a document and the class of the agreement table each belongs to.
const DOCUMENT: [(&str, &str); 12] = [
    ("words", "counts"),
    ("sentences", "counts"),
    ("paragraphs", "counts"),
    ("total_findings", "tallies"),
    ("errors", "tallies"),
    ("warnings", "tallies"),
    ("suggestions", "tallies"),
    ("per_100_words", "density"),
    ("ai_register", "density"),
    ("prose", "density"),
    ("score", "score"),
    ("gate", "gate"),
];

/// The classes of the agreement table, in order.
const CLASSES: [&str; 12] = [
    "findings",
    "end",
    "message",
    "ai_signal",
    "replacement",
    "counts",
    "tallies",
    "density",
    "score",
    "categories",
    "gate",
    "exit",
];

/// A finding whose golden span is null had its code spans masked by 2.x, so its end position
/// cannot be proved: both sides drop the end and the span. Every other fact is compared.
fn mask(want: &mut Value, got: &mut Value) {
    let findings = want["document"]["findings"].as_array_mut().unwrap();
    let masked: Vec<(String, String, String)> = findings
        .iter()
        .filter(|f| field(f, "span").is_null())
        .map(|f| (s(f, "rule_id"), s(f, "line"), s(f, "column")))
        .collect();
    let blank = |f: &mut Value| {
        let o = f.as_object_mut().unwrap();
        for k in ["span", "end_line", "end_column"] {
            o.insert(k.into(), Value::Null);
        }
    };
    findings
        .iter_mut()
        .filter(|f| field(f, "span").is_null())
        .for_each(blank);
    for f in got["findings"].as_array_mut().unwrap() {
        if masked.contains(&(s(f, "rule_id"), s(f, "line"), s(f, "column"))) {
            blank(f);
        }
    }
}

/// Whether an unchecked entry makes its document incomplete, as `incomplete` in
/// `scripts/contract/golden.py` decides: a recorded 2.x entry is a string and always does, and
/// a 3.x notice does unless its level is exactly `"info"`.
fn incomplete(entry: &Value) -> bool {
    entry["level"].as_str() != Some("info")
}

/// The exit status of one document: 2 when a check did not run, else 0 or 1 by its gate.
fn exit_of(doc: &Value) -> i64 {
    if doc["unchecked"].as_array().unwrap().iter().any(incomplete) {
        2
    } else {
        i64::from(!doc["gate"]["passed"].as_bool().unwrap())
    }
}

/// A finding reduced to the facts of the golden projection.
fn reduced(f: &Value) -> Value {
    let mut out = identity(f);
    for (_, keys) in ATTRIBUTES {
        for k in keys {
            out[*k] = field(f, k).clone();
        }
    }
    out
}

/// The findings of a document, reduced, with their identity, in a fixed order.
fn sorted(doc: &Value) -> Vec<(String, Value)> {
    let mut all: Vec<(String, Value)> = doc["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (identity(f).to_string(), reduced(f)))
        .collect();
    all.sort_by_key(|(k, f)| (k.clone(), f.to_string()));
    all
}

/// Every way the engine's document differs from the golden one, as the exact values Rust
/// reports. An empty object means the two agree.
///
/// - `missing`: golden findings that Rust does not report (identity only);
/// - `extra`: Rust findings that the golden does not hold, with every fact;
/// - `changed`: findings with the same identity whose `end`, `message`, `ai_signal` or
///   `replacement` differ, with Rust's values;
/// - `document`: the scalar facts that differ, with Rust's values; `categories` holds the
///   Rust entry of each category that differs;
/// - `exit` and `unchecked`: Rust's exit status and notice codes.
fn differences(want: &Value, got: &Value) -> serde_json::Map<String, Value> {
    let mut out = serde_json::Map::new();
    let w = &want["document"];
    let (mut left, mut right) = (sorted(w), sorted(got));
    let (mut missing, mut extra, mut changed) = (Vec::new(), Vec::new(), Vec::new());
    // Identical findings cancel first; what is left pairs by identity.
    let mut i = 0;
    while i < left.len() {
        if let Some(j) = right.iter().position(|r| r.1 == left[i].1) {
            right.remove(j);
            left.remove(i);
        } else {
            i += 1;
        }
    }
    for (key, f) in left {
        if let Some(j) = right.iter().position(|r| r.0 == key) {
            let (_, g) = right.remove(j);
            let mut attrs = serde_json::Map::new();
            for (_, keys) in ATTRIBUTES {
                for k in keys {
                    if field(&f, k) != field(&g, k) {
                        attrs.insert((*k).to_owned(), field(&g, k).clone());
                    }
                }
            }
            let mut entry = identity(&f);
            entry["rust"] = Value::Object(attrs);
            changed.push(entry);
        } else {
            missing.push(identity(&f));
        }
    }
    // An extra finding is recorded whole, so a change to any of its facts is a difference.
    extra.extend(right.into_iter().map(|(_, g)| g));
    for (name, list) in [("missing", missing), ("extra", extra), ("changed", changed)] {
        if !list.is_empty() {
            out.insert(name.to_owned(), Value::Array(list));
        }
    }
    let mut document = serde_json::Map::new();
    for (k, _) in DOCUMENT {
        if field(w, k) != field(got, k) {
            document.insert(k.to_owned(), field(got, k).clone());
        }
    }
    let by_name = |doc: &Value| -> BTreeMap<String, Value> {
        doc["categories"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| (s(c, "category"), c.clone()))
            .collect()
    };
    let (wc, gc) = (by_name(w), by_name(got));
    let categories: serde_json::Map<String, Value> = gc
        .iter()
        .filter(|(name, c)| wc.get(*name) != Some(c))
        .map(|(name, c)| (name.trim_matches('"').to_owned(), c.clone()))
        .collect();
    let names = |m: &BTreeMap<String, Value>| {
        m.keys()
            .map(|k| k.trim_matches('"').to_owned())
            .collect::<BTreeSet<_>>()
    };
    let (wn, gn) = (names(&wc), names(&gc));
    assert_eq!(
        wn,
        gn,
        "the category names differ after the deltas: missing {:?}, extra {:?}",
        wn.difference(&gn).collect::<Vec<_>>(),
        gn.difference(&wn).collect::<Vec<_>>(),
    );
    if !categories.is_empty() {
        document.insert("categories".to_owned(), Value::Object(categories));
    }
    if !document.is_empty() {
        out.insert("document".to_owned(), Value::Object(document));
    }
    if want["exit_code"].as_i64().unwrap() != exit_of(got) {
        out.insert("exit".to_owned(), json!(exit_of(got)));
    }
    let messages = |doc: &Value| -> Vec<String> {
        doc["unchecked"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n.get("message").map_or_else(|| n.clone(), Clone::clone))
            .map(|m| m.as_str().unwrap().to_owned())
            .collect()
    };
    if messages(w) != messages(got) {
        let codes: Vec<&Value> = got["unchecked"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| &n["code"])
            .collect();
        out.insert("unchecked".to_owned(), json!(codes));
    }
    out
}

/// The classes of the agreement table in which `diff` records a difference.
fn classes_of(diff: &serde_json::Map<String, Value>) -> Vec<&'static str> {
    let mut classes = Vec::new();
    let mut add = |c: &'static str| {
        if !classes.contains(&c) {
            classes.push(c);
        }
    };
    if diff.contains_key("missing") || diff.contains_key("extra") {
        add("findings");
    }
    for entry in diff
        .get("changed")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        for (class, keys) in ATTRIBUTES {
            if keys.iter().any(|k| entry["rust"].get(k).is_some()) {
                add(class);
            }
        }
    }
    for (k, class) in DOCUMENT {
        if diff.get("document").is_some_and(|d| d.get(k).is_some()) {
            add(class);
        }
    }
    if diff
        .get("document")
        .is_some_and(|d| d.get("categories").is_some())
    {
        add("categories");
    }
    if diff.contains_key("exit") {
        add("exit");
    }
    classes
}

/// The golden modes a delta can list (`tests/golden/v3/README.md`).
const MODES: [&str; 3] = ["parity", "preserve", "policy"];

/// The top-level keys every delta kind takes, and the ones each kind adds, as in
/// `scripts/contract/golden.py`.
const COMMON_DELTA_KEYS: [&str; 8] = [
    "input",
    "profile",
    "kind",
    "reason",
    "approved_by",
    "modes",
    "document",
    "run",
];
const DELTA_KEYS: [(&str, &[&str]); 4] = [
    ("removed", &["rule_id", "line", "column"]),
    ("changed", &["rule_id", "line", "column", "set", "clear"]),
    ("added", &["finding", "clear"]),
    ("document", &["exit_code"]),
];
/// The range keys mark an unverifiable 2.x range when null, so no delta clears them.
const RANGE_KEYS: [&str; 3] = ["span", "end_line", "end_column"];

/// Refuse a delta whose shape or target this harness cannot apply as written, as
/// `check_delta` in `scripts/contract/golden.py` does.
fn check_delta(d: &toml::Table, input_ids: &[String]) -> Result<(), String> {
    let text = |k: &str| d.get(k).and_then(toml::Value::as_str).unwrap_or_default();
    let kind = text("kind");
    if kind == "rule" {
        return check_rule_delta(d);
    }
    let Some((_, own)) = DELTA_KEYS.iter().find(|(k, _)| *k == kind) else {
        return Err(format!("delta has unknown kind `{kind}`: {d}"));
    };
    if let Some(key) = d
        .keys()
        .find(|k| !COMMON_DELTA_KEYS.contains(&k.as_str()) && !own.contains(&k.as_str()))
    {
        return Err(format!("a {kind} delta does not take key `{key}`: {d}"));
    }
    if !input_ids.iter().any(|i| i == text("input")) {
        return Err(format!(
            "delta names unknown input `{}`: {d}",
            text("input")
        ));
    }
    if !PROFILES.contains(&text("profile")) {
        return Err(format!(
            "delta names unknown profile `{}`: {d}",
            text("profile")
        ));
    }
    let empty = Vec::new();
    let clear = match d.get("clear") {
        None => &empty,
        Some(v) => v
            .as_array()
            .filter(|keys| keys.iter().all(toml::Value::is_str))
            .ok_or_else(|| format!("delta key `clear` is not a list of strings: {d}"))?,
    };
    if let Some(key) = RANGE_KEYS
        .iter()
        .find(|k| clear.iter().any(|c| c.as_str() == Some(**k)))
    {
        return Err(format!("delta must not clear the range key `{key}`: {d}"));
    }
    let set = d
        .get("set")
        .and_then(toml::Value::as_table)
        .is_some_and(|t| !t.is_empty());
    if kind == "changed" && !set && clear.is_empty() {
        return Err(format!(
            "a changed delta needs a nonempty `set` or `clear`: {d}"
        ));
    }
    if d.get("document")
        .and_then(toml::Value::as_table)
        .is_some_and(|t| t.contains_key("findings"))
    {
        return Err(format!(
            "delta key `document` must not hold `findings`: {d}"
        ));
    }
    // The payload tables may set only the facts the comparison reads.
    let known = |key: &str, k: &str| {
        if key == "document" {
            DOCUMENT.iter().any(|(n, _)| *n == k) || ["categories", "unchecked"].contains(&k)
        } else {
            FINDING_KEYS.contains(&k)
        }
    };
    for key in ["set", "finding", "document"] {
        let Some(value) = d.get(key) else { continue };
        let table = value
            .as_table()
            .ok_or_else(|| format!("delta key `{key}` is not a table: {d}"))?;
        if let Some(unknown) = table.keys().find(|k| !known(key, k)) {
            return Err(format!(
                "delta key `{key}` has unknown key `{unknown}`: {d}"
            ));
        }
    }
    let set = d.get("set").and_then(toml::Value::as_table);
    if let Some(both) = clear
        .iter()
        .filter_map(toml::Value::as_str)
        .find(|k| set.is_some_and(|t| t.contains_key(*k)))
    {
        return Err(format!(
            "delta lists `{both}` both as a value and in `clear`: {d}"
        ));
    }
    check_category_patches(categories_of(d.get("document")))?;
    let summary = d
        .get("run")
        .and_then(toml::Value::as_table)
        .and_then(|r| r.get("summary"));
    check_category_patches(categories_of(summary))
}

/// The `categories` of a `document` or run `summary` table, if it has one.
fn categories_of(table: Option<&toml::Value>) -> Option<&toml::Value> {
    table
        .and_then(toml::Value::as_table)
        .and_then(|t| t.get("categories"))
}

/// The keys a keyed category patch may set, besides `clear`: every key of a recorded
/// category entry but its name (`CATEGORY_KEYS` in `scripts/contract/golden.py`).
const CATEGORY_KEYS: [&str; 9] = [
    "budget",
    "errors",
    "findings",
    "gating_per_100_words",
    "over_budget",
    "per_100_words",
    "score",
    "suggestions",
    "warnings",
];

/// Refuse a keyed `categories` table that `merge_categories` cannot apply as written, as
/// `check_category_patches` in `scripts/contract/golden.py` does. A list replaces the
/// recorded entries and is not checked here. Each patch sets only `CATEGORY_KEYS`, and its
/// `clear` is a list of `CLEARABLE_CATEGORY_KEYS` that the patch does not also set.
fn check_category_patches(table: Option<&toml::Value>) -> Result<(), String> {
    let Some(table) = table.and_then(toml::Value::as_table) else {
        return Ok(());
    };
    for (name, patch) in table {
        let patch = patch
            .as_table()
            .ok_or_else(|| format!("category patch of `{name}` is not a table: {patch}"))?;
        let empty = Vec::new();
        let clear = match patch.get("clear") {
            None => &empty,
            Some(v) => v
                .as_array()
                .filter(|keys| keys.iter().all(toml::Value::is_str))
                .ok_or_else(|| format!("category patch of `{name}`: `clear` clears only a list"))?,
        };
        if let Some(bad) = clear
            .iter()
            .filter_map(toml::Value::as_str)
            .find(|k| !CLEARABLE_CATEGORY_KEYS.contains(k))
        {
            return Err(format!(
                "a category patch clears only {CLEARABLE_CATEGORY_KEYS:?}, not `{bad}` of `{name}`"
            ));
        }
        if let Some(unknown) = patch
            .keys()
            .find(|k| *k != "clear" && !CATEGORY_KEYS.contains(&k.as_str()))
        {
            return Err(format!("delta sets unknown key `{unknown}` of `{name}`"));
        }
        if let Some(both) = clear
            .iter()
            .filter_map(toml::Value::as_str)
            .find(|k| patch.contains_key(*k))
        {
            return Err(format!(
                "category patch of `{name}` lists `{both}` both as a value and in clear"
            ));
        }
    }
    Ok(())
}

/// The keys a rule delta takes: it names no input, and moves every finding of one rule
/// or rule prefix (`check_rule_delta` in `scripts/contract/golden.py`).
const RULE_DELTA_KEYS: [&str; 9] = [
    "profile",
    "kind",
    "reason",
    "approved_by",
    "modes",
    "rule_id",
    "rule_prefix",
    "removed",
    "set",
];

/// Refuse a rule delta without one profile, one selector and one action.
fn check_rule_delta(d: &toml::Table) -> Result<(), String> {
    if let Some(key) = d.keys().find(|k| !RULE_DELTA_KEYS.contains(&k.as_str())) {
        return Err(format!("a rule delta does not take key `{key}`: {d}"));
    }
    let profile = d.get("profile").and_then(toml::Value::as_str);
    if !profile.is_some_and(|p| PROFILES.contains(&p)) {
        return Err(format!("delta names unknown profile `{profile:?}`: {d}"));
    }
    if d.contains_key("rule_id") == d.contains_key("rule_prefix") {
        return Err(format!(
            "a rule delta needs exactly one of `rule_id` and `rule_prefix`: {d}"
        ));
    }
    let selector = if d.contains_key("rule_id") {
        "rule_id"
    } else {
        "rule_prefix"
    };
    if d[selector].as_str().is_none_or(str::is_empty) {
        return Err(format!(
            "a rule delta `{selector}` is not a nonempty string: {d}"
        ));
    }
    if d.contains_key("removed") == d.contains_key("set") {
        return Err(format!(
            "a rule delta needs exactly one of `removed` and `set`: {d}"
        ));
    }
    if d.get("removed").is_some_and(|v| v.as_bool() != Some(true)) {
        return Err(format!("a rule delta takes only `removed = true`: {d}"));
    }
    if let Some(set) = d.get("set") {
        let severity = set
            .as_table()
            .filter(|t| t.len() == 1)
            .and_then(|t| t.get("severity"))
            .ok_or_else(|| format!("a rule delta `set` takes only `severity`: {d}"))?;
        if !severity
            .as_str()
            .is_some_and(|s| ["error", "warning", "suggestion"].contains(&s))
        {
            return Err(format!("a rule delta sets an unknown severity: {d}"));
        }
    }
    Ok(())
}

/// The deltas of `source` that apply in `mode`. A delta without `modes` applies to
/// `policy`. Every entry is validated first, so a misspelled mode is an error even when
/// no listed mode would select the entry.
fn deltas_for(source: &str, mode: &str) -> Result<Vec<toml::Table>, String> {
    let doc: toml::Table = source.parse().map_err(|e| format!("{e}"))?;
    let all: Vec<toml::Table> = doc
        .get("delta")
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .map(|d| d.as_table().unwrap().clone())
        .collect();
    let input_ids: Vec<String> = inputs().into_iter().map(|e| e.id).collect();
    for d in &all {
        check_delta(d, &input_ids)?;
        let Some(list) = d.get("modes") else { continue };
        for m in list.as_array().ok_or("`modes` is not a list")? {
            let m = m.as_str().ok_or("a mode is not a string")?;
            if !MODES.contains(&m) {
                return Err(format!("unknown mode `{m}`"));
            }
        }
    }
    Ok(all
        .into_iter()
        .filter(|d| match d.get("modes") {
            None => mode == "policy",
            Some(list) => list
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m.as_str() == Some(mode)),
        })
        .collect())
}

/// The expectation of the engine run: the parity golden with the reviewed deltas that list
/// `parity` applied, as `scripts/contract/golden.py` does for a 3.0 candidate. A `document`
/// delta names no finding: it moves only the `document` facts, and its optional `exit_code`
/// replaces the expected exit status.
fn apply_deltas(want: &mut Value, deltas: &[toml::Table], profile: &str, input: &str) {
    let mut exit_code = None;
    for d in deltas {
        if d.get("input").and_then(toml::Value::as_str) != Some(input)
            || d["profile"].as_str() != Some(profile)
        {
            continue;
        }
        let delta = serde_json::to_value(d).unwrap();
        let doc = &mut want["document"];
        let findings = doc["findings"].as_array_mut().unwrap();
        if delta["kind"] == "document" {
            if let Some(code) = delta.get("exit_code") {
                exit_code = Some(code.clone());
            }
        } else if delta["kind"] == "added" {
            let mut finding = json!({});
            apply_change(&mut finding, &delta["finding"], &delta);
            findings.push(finding);
        } else {
            let hit: Vec<usize> = findings
                .iter()
                .enumerate()
                .filter(|(_, f)| {
                    f["rule_id"] == delta["rule_id"]
                        && f["line"] == delta["line"]
                        && f["column"] == delta["column"]
                })
                .map(|(i, _)| i)
                .collect();
            assert_eq!(hit.len(), 1, "delta does not match one finding: {delta}");
            if delta["kind"] == "removed" {
                findings.remove(hit[0]);
            } else {
                apply_change(&mut findings[hit[0]], &delta["set"], &delta);
            }
        }
        for (k, v) in delta
            .get("document")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
        {
            if k == "categories" && v.is_object() {
                merge_categories(&mut doc[k], v);
            } else {
                doc[k] = v.clone();
            }
        }
        want["exit_code"] = exit_code
            .clone()
            .unwrap_or_else(|| json!(exit_of(&want["document"])));
    }
    // A rule delta applies after the others, to every finding of its rule or prefix.
    for d in deltas {
        if d["kind"].as_str() != Some("rule") || d["profile"].as_str() != Some(profile) {
            continue;
        }
        let hit = |f: &Value| {
            let id = f["rule_id"].as_str().unwrap_or_default();
            match (d.get("rule_id"), d.get("rule_prefix")) {
                (Some(r), _) => r.as_str() == Some(id),
                (_, Some(p)) => id.starts_with(p.as_str().unwrap_or_default()),
                _ => false,
            }
        };
        let findings = want["document"]["findings"].as_array_mut().unwrap();
        if d.contains_key("removed") {
            findings.retain(|f| !hit(f));
        }
        if let Some(severity) = d.get("set").and_then(|s| s.get("severity")) {
            for f in findings.iter_mut().filter(|f| hit(f)) {
                f["severity"] = json!(severity.as_str());
            }
        }
    }
}

/// The category keys a keyed patch may set to null with `clear`: TOML has no null.
const CLEARABLE_CATEGORY_KEYS: [&str; 1] = ["budget"];

/// Merge a `categories` table keyed by category name into the recorded entries: each entry
/// takes the keys its table sets and keeps the rest (a null `budget` among them), and the
/// keys its `clear` list names become null. `deltas_for` checked each patch first
/// (`check_category_patches`); a name or key the recorded entries lack panics. A
/// `categories` list replaces the recorded one instead.
fn merge_categories(recorded: &mut Value, table: &Value) {
    for (name, patch) in table.as_object().unwrap() {
        let rows = recorded.as_array_mut().unwrap();
        let Some(at) = rows.iter().position(|c| c["category"] == name.as_str()) else {
            // A category the recorded 2.x output cannot hold, such as `spelling`, which 2.x
            // scored inside `ste-words`: the patch is the whole row, with the keys of a
            // recorded row.
            let mut row = serde_json::Map::new();
            row.insert("category".into(), json!(name));
            for (k, v) in patch.as_object().unwrap() {
                if k == "clear" {
                    for key in v.as_array().into_iter().flatten().filter_map(Value::as_str) {
                        row.insert(key.into(), Value::Null);
                    }
                } else {
                    row.insert(k.clone(), v.clone());
                }
            }
            let first = rows.first().and_then(Value::as_object);
            let same_keys = first
                .is_some_and(|f| f.len() == row.len() && f.keys().all(|k| row.contains_key(k)));
            assert!(same_keys, "delta names unknown category `{name}`");
            rows.push(Value::Object(row));
            rows.sort_by(|a, b| a["category"].as_str().cmp(&b["category"].as_str()));
            continue;
        };
        let entry = &mut rows[at];
        for (k, v) in patch.as_object().unwrap() {
            if k == "clear" {
                for key in v.as_array().into_iter().flatten().filter_map(Value::as_str) {
                    entry[key] = Value::Null;
                }
                continue;
            }
            assert!(
                entry.get(k).is_some(),
                "delta sets unknown key `{k}` of `{name}`"
            );
            entry[k] = v.clone();
        }
    }
}

/// The keys of a finding in the golden projection (`_finding_3` in `golden.py`).
const FINDING_KEYS: [&str; 12] = [
    "rule_id",
    "category",
    "severity",
    "line",
    "column",
    "end_line",
    "end_column",
    "span",
    "matched_text",
    "message",
    "ai_signal",
    "replacement",
];

/// Merge `values` (the `set` of a `changed` delta, the `finding` of an `added` one) into a
/// finding, then set each key of the delta's `clear` to null. TOML has no null, so `clear`
/// lists the keys to null. A key in both, or one outside the projection, panics.
fn apply_change(finding: &mut Value, values: &Value, delta: &Value) {
    let empty = serde_json::Map::new();
    let patch = values.as_object().unwrap_or(&empty);
    let clear: Vec<&str> = delta
        .get("clear")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|k| k.as_str().unwrap())
        .collect();
    for k in &clear {
        assert!(
            !patch.contains_key(*k),
            "delta lists `{k}` both as a value and in `clear`: {delta}"
        );
        assert!(
            FINDING_KEYS.contains(k),
            "delta clears unknown finding key `{k}`: {delta}"
        );
    }
    for (k, v) in patch {
        finding[k] = v.clone();
    }
    for k in clear {
        finding[k] = Value::Null;
    }
}

fn recorded_deltas(mode: &str) -> Vec<toml::Table> {
    let text = std::fs::read_to_string(root().join("tests/golden/v3/policy/deltas.toml")).unwrap();
    deltas_for(&text, mode).unwrap_or_else(|e| panic!("deltas.toml: {e}"))
}

fn divergence_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden-divergences.json")
}

/// 2.x recorded the replacement of a substitution as the rule gives it and cased it when it
/// applied the fix (`diff_scope.py`): an upper-case match gives an upper-case replacement and
/// a capitalised match a capitalised one. Rust reports the replacement in that final case, so
/// the recorded one is cased the same way before the comparison. The golden data stays as
/// recorded.
///
/// The rule is ASCII-only, like `recased` in `scripts/contract/golden.py`: a match with an
/// ASCII upper-case letter and no ASCII lower-case one upper-cases the ASCII letters of the
/// replacement, and a match that starts with an ASCII upper-case letter upper-cases the first
/// character of the replacement if it is ASCII. The goldens hold only ASCII replacement
/// matches, and Python and Rust ship different Unicode versions, so Unicode-aware casing would
/// make the two harnesses disagree. A future golden with a non-ASCII match can differ from
/// the engine's `preserve_case`: a loud false fail, not a false pass.
///
/// A run without a `document` is left as it is. A `document` whose `findings` is not an
/// array is a broken golden file, and the panic names `run`.
fn recase_replacements(run: &str, want: &mut Value) {
    let Some(document) = want.get_mut("document").filter(|d| !d.is_null()) else {
        return;
    };
    let Some(findings) = document.get_mut("findings").and_then(Value::as_array_mut) else {
        panic!("golden {run}: `document.findings` is not an array");
    };
    for f in findings {
        let (Some(matched), Some(replacement)) = (
            f["matched_text"].as_str().map(str::to_owned),
            f["replacement"].as_str().map(str::to_owned),
        ) else {
            continue;
        };
        let cased = if matched.chars().any(|c| c.is_ascii_uppercase())
            && !matched.chars().any(|c| c.is_ascii_lowercase())
        {
            replacement.to_ascii_uppercase()
        } else if matched
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_uppercase())
        {
            let mut chars = replacement.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_ascii_uppercase().to_string() + chars.as_str()
            })
        } else {
            replacement
        };
        f["replacement"] = Value::String(cased);
    }
}

/// The difference between one engine document and the parity golden of `profile/id` with the
/// reviewed `deltas` applied. This is the comparison every run goes through.
fn compare_run(
    profile: &str,
    id: &str,
    deltas: &[toml::Table],
    mut got: Value,
) -> serde_json::Map<String, Value> {
    let path = format!("tests/golden/v3/parity/{profile}/{id}.json");
    let mut want = read_json(&root().join(path));
    apply_deltas(&mut want, deltas, profile, id);
    recase_replacements(&format!("{profile}/{id}"), &mut want);
    mask(&mut want, &mut got);
    differences(&want, &got)
}

/// Lint every input of `tier` at every profile and return the differences, by `profile/id`.
/// Runs that the engine skips (RST without docutils) are absent.
fn compute(tier: &str) -> BTreeMap<String, serde_json::Map<String, Value>> {
    let mut runs = BTreeMap::new();
    let deltas = recorded_deltas("parity");
    for profile in PROFILES {
        let engine = golden_engine(profile).with_rst(rst_options());
        for entry in inputs()
            .iter()
            .filter(|e| e.tier == tier && !skipped(&e.id))
        {
            let Some(got) = lint(&engine, entry) else {
                continue;
            };
            runs.insert(
                format!("{profile}/{}", entry.id),
                compare_run(profile, &entry.id, &deltas, got),
            );
        }
    }
    runs
}

fn check_tier(tier: &str) {
    let stored = read_json(&divergence_path());
    let runs = compute(tier);
    let mut problems = Vec::new();
    let mut agree: BTreeMap<&str, usize> = BTreeMap::new();
    let (mut exact_want, mut exact_got) = (0, 0);
    for (key, diff) in &runs {
        let expected = stored["runs"]
            .get(key)
            .cloned()
            .unwrap_or_else(|| json!({}));
        if expected != Value::Object(diff.clone()) {
            problems.push(format!(
                "{key}\n  recorded: {expected}\n  actual:   {}",
                Value::Object(diff.clone())
            ));
        }
        let classes = classes_of(diff);
        for class in CLASSES {
            if !classes.contains(&class) {
                *agree.entry(class).or_default() += 1;
            }
        }
        let count = |k: &str| diff.get(k).and_then(Value::as_array).map_or(0, Vec::len);
        let want_total = {
            let id = key.split_once('/').unwrap();
            let golden =
                read_json(&root().join(format!("tests/golden/v3/parity/{}/{}.json", id.0, id.1)));
            golden["document"]["findings"].as_array().unwrap().len()
        };
        exact_want += want_total;
        exact_got += want_total - count("missing");
    }
    let table: Vec<String> = CLASSES
        .iter()
        .map(|c| format!("{c} {}/{}", agree.get(c).copied().unwrap_or(0), runs.len()))
        .collect();
    println!(
        "AGREEMENT {tier} ({} runs): {}; golden findings that Rust reports {exact_got}/{exact_want}",
        runs.len(),
        table.join(", ")
    );
    assert!(
        problems.is_empty(),
        "{} runs differ from golden-divergences.json (record with `GOLDEN_RECORD=1 cargo test -p slopvac-engine --test golden record -- --ignored` and review the diff):\n{}",
        problems.len(),
        problems.join("\n")
    );
}

mod golden {
    use super::*;

    #[test]
    fn rule_examples_agree_with_the_golden() {
        check_tier("rule-examples");
    }

    #[test]
    fn stacklok_pages_agree_with_the_golden() {
        check_tier("stacklok");
    }

    #[test]
    fn issue_samples_agree_with_the_golden() {
        check_tier("issues");
    }

    #[test]
    fn format_samples_agree_with_the_golden() {
        check_tier("formats");
    }

    #[test]
    fn corpus_documents_agree_with_the_golden() {
        check_tier("corpus");
    }

    /// The `bom` vector of `schemas/v3/conformance/positions/vectors.json`: the BOM keeps its
    /// three bytes but is not a column, so line 1 column 2 is byte 4 (`H` is at 3, `i` at 4).
    #[test]
    fn a_leading_bom_is_not_a_column() {
        let findings = json!({"findings": [{"line": 1, "column": 2}]});
        let projected = project_value(findings, "\u{feff}Hi\nyo");
        assert_eq!(
            projected["findings"][0]["span"],
            json!({"start": 4, "end": 4})
        );
    }

    /// Every recorded difference belongs to a run of the suite and has a reason; every reason
    /// belongs to a recorded difference.
    #[test]
    fn the_divergence_file_matches_the_suite() {
        let stored = read_json(&divergence_path());
        let ids: Vec<String> = inputs().into_iter().map(|e| e.id).collect();
        let mut recorded_inputs = Vec::new();
        for (key, diff) in stored["runs"].as_object().unwrap() {
            let (profile, id) = key.split_once('/').unwrap();
            assert!(PROFILES.contains(&profile), "{key}: unknown profile");
            assert!(ids.iter().any(|i| i == id), "{key}: not a golden input");
            assert!(!skipped(id), "{key}: the input is skipped");
            assert!(!diff.as_object().unwrap().is_empty(), "{key}: empty entry");
            recorded_inputs.push(id.to_owned());
        }
        let reasons = stored["reasons"].as_object().unwrap();
        for id in &recorded_inputs {
            let reason = reasons.get(id).and_then(Value::as_str);
            assert!(
                reason.is_some_and(|r| !r.is_empty() && !r.starts_with("TODO")),
                "{id}: no reason"
            );
        }
        for id in reasons.keys() {
            assert!(
                recorded_inputs.contains(id),
                "{id}: a reason without a recorded difference"
            );
        }
    }
}

/// Rewrite `runs` in `golden-divergences.json` from the current engine, keeping the reasons.
/// Run it by hand, then read the diff: each change is a new or changed difference.
#[test]
#[ignore = "writes tests/golden-divergences.json; run with GOLDEN_RECORD=1"]
fn record() {
    assert!(
        std::env::var_os("GOLDEN_RECORD").is_some(),
        "set GOLDEN_RECORD=1 to rewrite the file"
    );
    assert!(
        RstAdapter::new(rst_options()).interpreter().is_ok(),
        "recording needs docutils for the RST sample"
    );
    let old = read_json(&divergence_path());
    let mut runs = serde_json::Map::new();
    let mut reasons = serde_json::Map::new();
    for tier in ["rule-examples", "stacklok", "issues", "formats", "corpus"] {
        for (key, diff) in compute(tier) {
            if diff.is_empty() {
                continue;
            }
            let id = key.split_once('/').unwrap().1.to_owned();
            let reason = old["reasons"]
                .get(&id)
                .cloned()
                .unwrap_or_else(|| json!("TODO: explain"));
            reasons.insert(id, reason);
            runs.insert(key, Value::Object(diff));
        }
    }
    let file = json!({"reasons": reasons, "runs": runs});
    std::fs::write(
        divergence_path(),
        serde_json::to_string_pretty(&file).unwrap() + "\n",
    )
    .unwrap();
}

/// Every finding that the markup does not change reads back from its byte span as its matched
/// text. This checks the span of Rust itself, which the golden cannot ground for masked findings.
#[test]
fn findings_point_at_their_matched_text() {
    let engine = legacy_engine("normal");
    let mut checked = 0;
    for entry in inputs().iter().filter(|e| e.language == "markdown") {
        let text = std::fs::read_to_string(&entry.path).unwrap();
        let doc = engine.lint(&Input::markdown(&entry.id, &text)).unwrap();
        for f in &doc.findings {
            // A metric finding has a line and no range.
            let Some(extent) = f.extent() else { continue };
            let source = &text[extent.span.start()..extent.span.end()];
            // Projected text differs from the source for entities, markup and soft wraps.
            if !f.matched_text().contains(['\n', '\0', '&', '*', '[', '`'])
                && !source.contains(['\n', '&', '*', '[', '`'])
            {
                assert_eq!(source, f.matched_text(), "{} {}", entry.id, f.rule_id());
                checked += 1;
            }
        }
    }
    assert!(checked > 500, "only {checked} findings were checked");
}

#[test]
fn every_skipped_input_is_in_the_suite() {
    let ids: Vec<String> = inputs().into_iter().map(|e| e.id).collect();
    for (id, _, _) in SKIPPED {
        assert!(ids.iter().any(|i| i == id), "{id} is not a golden input");
    }
}

/// An engine that reports nothing must not pass: the recorded differences are exact, so an
/// empty report differs from every golden document that holds findings.
#[test]
fn an_empty_report_is_a_difference() {
    let want = read_json(&root().join("tests/golden/v3/parity/normal/issue-254.json"));
    let mut got = project(
        &legacy_engine("normal")
            .lint(&Input::markdown("empty.md", ""))
            .unwrap(),
        "",
    );
    got["findings"] = json!([]);
    let diff = differences(&want, &got);
    assert_eq!(diff["missing"].as_array().unwrap().len(), 3);
    assert!(diff.contains_key("document"));
}

fn base_pair() -> (Value, Value) {
    let want = read_json(&root().join("tests/golden/v3/parity/normal/issue-254.json"));
    let got = want["document"].clone();
    (want, got)
}

fn set_first(doc: &mut Value, key: &str, value: Value) {
    doc["findings"][0][key] = value;
}

#[test]
fn identical_documents_have_no_difference() {
    let (want, got) = base_pair();
    assert!(differences(&want, &got).is_empty());
}

/// A change to any fact of a finding the golden also holds is recorded under `changed`.
#[test]
fn a_changed_fact_of_a_matched_finding_is_a_difference() {
    for (key, value) in [
        ("message", json!("other")),
        ("replacement", json!("other")),
        ("ai_signal", json!("strong")),
        ("end_column", json!(999)),
    ] {
        let (want, mut got) = base_pair();
        set_first(&mut got, key, value);
        assert!(differences(&want, &got).contains_key("changed"), "{key}");
    }
}

/// The recorded replacement takes the case of the match, as 2.x applied it, and Rust must
/// report that case: the other cases of the same text are differences.
#[rstest]
#[case::lower_match_lower_replacement("example", "following one", true)]
#[case::title_match_title_replacement("Example", "Following one", true)]
#[case::upper_match_upper_replacement("EXAMPLE", "FOLLOWING ONE", true)]
#[case::title_match_lower_replacement("Example", "following one", false)]
#[case::title_match_upper_replacement("Example", "FOLLOWING ONE", false)]
#[case::upper_match_title_replacement("EXAMPLE", "Following one", false)]
#[case::lower_match_title_replacement("example", "Following one", false)]
fn the_recorded_replacement_is_cased_like_the_match(
    #[case] matched: &str,
    #[case] reported: &str,
    #[case] agrees: bool,
) {
    let (mut want, mut got) = base_pair();
    want["document"]["findings"][0]["matched_text"] = json!(matched);
    want["document"]["findings"][0]["replacement"] = json!("following one");
    set_first(&mut got, "matched_text", json!(matched));
    set_first(&mut got, "replacement", json!(reported));
    recase_replacements("test", &mut want);
    assert_eq!(differences(&want, &got).is_empty(), agrees);
}

/// Only ASCII letters decide the case: Python and Rust ship different Unicode versions, and
/// U+16EA0 is upper-case in Unicode 17 but not in 16. The expected cases are written out.
#[rstest]
#[case::unicode_17_letter("\u{16EA0}", "begin", "begin")]
#[case::non_ascii_capital("Ünder", "begin", "begin")]
#[case::ascii_caps_beside_non_ascii("ÜNDER", "begin", "BEGIN")]
#[case::non_ascii_replacement_head("Start", "élan", "élan")]
#[case::non_ascii_replacement_caps("START", "ünder", "üNDER")]
fn recasing_looks_at_ascii_letters_only(
    #[case] matched: &str,
    #[case] replacement: &str,
    #[case] cased: &str,
) {
    let (mut want, mut got) = base_pair();
    want["document"]["findings"][0]["matched_text"] = json!(matched);
    want["document"]["findings"][0]["replacement"] = json!(replacement);
    set_first(&mut got, "matched_text", json!(matched));
    set_first(&mut got, "replacement", json!(cased));
    recase_replacements("test", &mut want);
    assert!(differences(&want, &got).is_empty());
    // A report that keeps the uncased replacement differs exactly when the rule recases.
    set_first(&mut got, "replacement", json!(replacement));
    assert_eq!(differences(&want, &got).is_empty(), cased == replacement);
}

/// Only a 3.x notice below warning level leaves a document complete, as in `incomplete` of
/// `scripts/contract/golden.py`. A recorded 2.x entry is a string and always makes it incomplete.
#[rstest]
#[case::info_notice(json!([{"code": "comment-rules-not-run", "level": "info", "message": "m"}]), None)]
#[case::warning_notice(json!([{"code": "c", "level": "warning", "message": "m"}]), Some(2))]
#[case::notice_without_level(json!([{"code": "c", "message": "m"}]), Some(2))]
#[case::notice_with_null_level(json!([{"code": "c", "level": null, "message": "m"}]), Some(2))]
#[case::info_beside_warning(json!([{"code": "a", "level": "info", "message": "m"}, {"code": "b", "level": "warning", "message": "n"}]), Some(2))]
#[case::recorded_string(json!(["m"]), Some(2))]
fn only_a_non_info_notice_or_a_2x_string_exits_2(
    #[case] unchecked: Value,
    #[case] exit: Option<i64>,
) {
    let (mut want, mut got) = base_pair();
    want["exit_code"] = json!(0);
    want["document"]["gate"]["passed"] = json!(true);
    got["gate"]["passed"] = json!(true);
    let messages: Vec<Value> = unchecked
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n.get("message").map_or_else(|| n.clone(), Clone::clone))
        .collect();
    want["document"]["unchecked"] = json!(messages);
    got["unchecked"] = unchecked;
    assert_eq!(
        differences(&want, &got).get("exit"),
        exit.map(Value::from).as_ref()
    );
}

/// A run without a document is left alone, and a normal one is recased.
#[rstest]
#[case::no_document(json!({"exit_code": 0}), json!({"exit_code": 0}))]
#[case::null_document(json!({"document": null}), json!({"document": null}))]
#[case::normal_document(
    json!({"document": {"findings": [{"matched_text": "Example", "replacement": "following one"}]}}),
    json!({"document": {"findings": [{"matched_text": "Example", "replacement": "Following one"}]}})
)]
fn recasing_accepts_the_shapes_of_a_golden_run(#[case] mut want: Value, #[case] expected: Value) {
    recase_replacements("normal/some-run", &mut want);
    assert_eq!(want, expected);
}

/// A document without a findings array is a broken golden file: the run stops and the
/// message names it.
#[rstest]
#[case::findings_missing(json!({"document": {}}))]
#[case::findings_null(json!({"document": {"findings": null}}))]
#[case::findings_not_array(json!({"document": {"findings": "none"}}))]
#[case::document_is_string(json!({"document": "none"}))]
#[case::document_is_array(json!({"document": []}))]
#[should_panic(expected = "golden normal/some-run:")]
fn recasing_rejects_a_document_without_a_findings_array(#[case] mut want: Value) {
    recase_replacements("normal/some-run", &mut want);
}

/// An extra finding is recorded whole: a changed fact makes a different record.
#[test]
fn a_changed_fact_of_an_extra_finding_changes_the_record() {
    let (mut want, got) = base_pair();
    want["document"]["findings"]
        .as_array_mut()
        .unwrap()
        .remove(0);
    let recorded = differences(&want, &got);
    assert_eq!(recorded["extra"].as_array().unwrap().len(), 1);
    for (key, value) in [
        ("message", json!("other")),
        ("replacement", json!("other")),
        ("matched_text", json!("other")),
        ("end_column", json!(999)),
        ("span", json!({"start": 1, "end": 2})),
    ] {
        let mut changed = got.clone();
        set_first(&mut changed, key, value);
        assert_ne!(differences(&want, &changed), recorded, "{key}");
    }
}

/// 2.x masks the end of a finding with code spans; the rest of that finding is still compared.
#[test]
fn a_masked_finding_is_compared_except_for_its_end() {
    let (mut want, got) = base_pair();
    for key in ["span", "end_line", "end_column"] {
        set_first(&mut want["document"], key, Value::Null);
    }
    let masked = |want: &Value, got: &Value| {
        let (mut want, mut got) = (want.clone(), got.clone());
        mask(&mut want, &mut got);
        differences(&want, &got)
    };
    assert!(masked(&want, &got).is_empty());
    let mut other_end = got.clone();
    set_first(&mut other_end, "end_column", json!(999));
    assert!(masked(&want, &other_end).is_empty());
    for (key, value) in [("message", json!("other")), ("replacement", json!("other"))] {
        let mut changed = got.clone();
        set_first(&mut changed, key, value);
        assert!(!masked(&want, &changed).is_empty(), "{key}");
    }
}

/// 2.x loses the matched text of a sentence with inline code followed by a parenthesis and
/// reports it empty. The native finding must carry the whole sentence, once.
#[test]
fn a_sentence_with_inline_code_and_a_parenthesis_matches_whole() {
    let text = "Install the snapshot reviewer with `cargo binstall cargo-insta` (or `cargo install cargo-insta --locked`) before you change a snapshot.\n";
    let doc = legacy_engine("normal")
        .lint(&Input::markdown("insta.md", text))
        .unwrap();
    let hits: Vec<&str> = doc
        .findings
        .iter()
        .filter(|f| f.rule_id().as_str() == "core:ste-procedural.condition-after-command")
        .map(slopvac_model::Finding::matched_text)
        .collect();
    assert_eq!(
        hits,
        [
            "Install the snapshot reviewer with `cargo binstall cargo-insta` (or `cargo install cargo-insta --locked`) before you change a snapshot."
        ]
    );
}

const SAMPLE: &str = r#"
[[delta]]
input = "issue-252"
profile = "normal"
kind = "document"
[[delta]]
input = "issue-253"
profile = "normal"
kind = "document"
modes = ["parity", "policy"]
[[delta]]
input = "issue-254"
profile = "normal"
kind = "document"
modes = ["parity", "preserve", "policy"]
"#;

fn sample_inputs(mode: &str) -> Vec<String> {
    deltas_for(SAMPLE, mode)
        .unwrap()
        .iter()
        .map(|d| d["input"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn a_delta_without_modes_applies_to_policy_only() {
    assert_eq!(sample_inputs("preserve"), ["issue-254"]);
    assert!(sample_inputs("policy").contains(&"issue-252".to_owned()));
    assert!(!sample_inputs("parity").contains(&"issue-252".to_owned()));
}

#[test]
fn a_delta_applies_to_the_modes_it_lists() {
    assert_eq!(sample_inputs("parity"), ["issue-253", "issue-254"]);
    assert_eq!(
        sample_inputs("policy"),
        ["issue-252", "issue-253", "issue-254"]
    );
}

#[test]
fn a_delta_that_lists_only_a_misspelled_mode_is_an_error() {
    let source = "[[delta]]\ninput = \"issue-254\"\nprofile = \"normal\"\nkind = \"document\"\nmodes = [\"not-a-mode\"]\n";
    for mode in MODES {
        assert_eq!(
            deltas_for(source, mode).unwrap_err(),
            "unknown mode `not-a-mode`"
        );
    }
}

#[test]
fn every_recorded_delta_names_known_modes() {
    for mode in MODES {
        recorded_deltas(mode);
    }
}

const RULE: &str = "[[delta]]\nkind = \"rule\"\nreason = \"r\"\napproved_by = \"a\"\n";

/// The `issue-254` golden at `normal` with the rule deltas of `source` applied.
fn with_rule_deltas(source: &str) -> Vec<(String, String)> {
    let (mut want, _) = base_pair();
    apply_deltas(
        &mut want,
        &deltas_for(source, "policy").unwrap(),
        "normal",
        "issue-254",
    );
    want["document"]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["rule_id"].as_str().unwrap().to_owned(),
                f["severity"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

#[test]
fn a_rule_delta_removes_every_finding_of_its_rule_id_in_its_profile_only() {
    let got = with_rule_deltas(&format!(
        "{RULE}profile = \"normal\"\nrule_id = \"core:ste-punctuation.semicolon-used\"\nremoved = true\n\
         {RULE}profile = \"strict\"\nrule_id = \"core:ai-tells-formatting.bold-spray\"\nremoved = true\n"
    ));
    let ids: Vec<&str> = got.iter().map(|(r, _)| r.as_str()).collect();
    assert_eq!(
        ids,
        [
            "core:ai-tells-formatting.bold-spray",
            "core:ste-procedural.condition-after-command"
        ]
    );
}

#[test]
fn a_rule_delta_sets_the_severity_of_every_finding_of_its_prefix_only() {
    let got = with_rule_deltas(&format!(
        "{RULE}profile = \"normal\"\nrule_prefix = \"core:ste-\"\nset = {{ severity = \"error\" }}\n\
         {RULE}profile = \"strict\"\nrule_prefix = \"core:ai-\"\nset = {{ severity = \"error\" }}\n"
    ));
    let severities: Vec<&str> = got.iter().map(|(_, s)| s.as_str()).collect();
    assert_eq!(severities, ["suggestion", "error", "error"]);
}

#[rstest]
#[case::takes_no_line("rule_id = \"a\"\nremoved = true\nline = 3", "line")]
#[case::id_and_prefix("rule_id = \"a\"\nrule_prefix = \"a\"\nremoved = true", "rule_prefix")]
#[case::no_selector("removed = true", "rule_prefix")]
#[case::removed_and_set(
    "rule_id = \"a\"\nremoved = true\nset = { severity = \"error\" }",
    "set"
)]
#[case::no_action("rule_id = \"a\"", "set")]
#[case::removed_false("rule_id = \"a\"\nremoved = false", "removed")]
#[case::set_message("rule_id = \"a\"\nset = { message = \"x\" }", "set")]
#[case::unknown_severity("rule_id = \"a\"\nset = { severity = \"fatal\" }", "fatal")]
#[case::empty_rule_id("rule_id = \"\"\nremoved = true", "nonempty string")]
#[case::empty_rule_prefix("rule_prefix = \"\"\nremoved = true", "nonempty string")]
#[case::numeric_rule_id("rule_id = 1\nremoved = true", "nonempty string")]
#[case::list_rule_prefix("rule_prefix = [\"core:\"]\nremoved = true", "nonempty string")]
fn a_malformed_rule_delta_is_an_error(#[case] body: &str, #[case] key: &str) {
    let err = deltas_for(&format!("{RULE}profile = \"normal\"\n{body}\n"), "policy").unwrap_err();
    assert!(err.contains(key), "{key}: {err}");
}

#[test]
fn a_rule_delta_without_a_profile_is_an_error() {
    let err = deltas_for(
        &format!("{RULE}rule_id = \"a\"\nremoved = true\n"),
        "policy",
    )
    .unwrap_err();
    assert!(err.contains("profile"), "{err}");
}

/// A delta fixture for `issue-254` at `normal`, built from the golden itself: the golden
/// document, the first finding, and a parity delta of `kind` for it.
fn delta_fixture(kind: &str, extra: &str) -> (Value, Value, Vec<toml::Table>) {
    let (want, document) = base_pair();
    assert!(document["findings"].as_array().unwrap().len() >= 2);
    let first = &document["findings"][0];
    let source = format!(
        "[[delta]]\ninput = \"issue-254\"\nprofile = \"normal\"\nkind = \"{kind}\"\nrule_id = {}\nline = {}\ncolumn = {}\nmodes = [\"parity\"]\n{extra}",
        first["rule_id"], first["line"], first["column"]
    );
    let deltas = deltas_for(&source, "parity").unwrap();
    (want, document, deltas)
}

fn without_first(document: &Value) -> Value {
    let mut out = document.clone();
    out["findings"].as_array_mut().unwrap().remove(0);
    out
}

#[test]
fn a_removed_delta_makes_the_comparison_expect_the_finding_gone() {
    let (_, document, deltas) = delta_fixture("removed", "");
    // The engine no longer reports the finding: that agrees with the delta.
    let diff = compare_run("normal", "issue-254", &deltas, without_first(&document));
    assert!(diff.is_empty(), "{diff:?}");
    // The engine still reports it: the comparison names exactly that finding.
    let diff = compare_run("normal", "issue-254", &deltas, document.clone());
    assert_eq!(diff["extra"].as_array().unwrap().len(), 1);
    assert_eq!(
        identity(&diff["extra"][0]),
        identity(&document["findings"][0])
    );
    assert_eq!(diff.len(), 1, "{diff:?}");
}

#[test]
fn a_removed_delta_leaves_the_other_findings_expected() {
    let (_, document, deltas) = delta_fixture("removed", "");
    let mut got = without_first(&document);
    got["findings"].as_array_mut().unwrap().remove(0);
    let diff = compare_run("normal", "issue-254", &deltas, got);
    let missing = diff["missing"].as_array().unwrap();
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0], identity(&document["findings"][1]));
    assert_eq!(diff.len(), 1, "{diff:?}");
}

#[test]
fn drift_unrelated_to_a_delta_is_still_rejected() {
    let (_, document, deltas) = delta_fixture("removed", "");
    let mut got = without_first(&document);
    got["findings"][0]["message"] = json!("a different message");
    let diff = compare_run("normal", "issue-254", &deltas, got);
    let changed = diff["changed"].as_array().unwrap();
    assert_eq!(changed.len(), 1);
    assert_eq!(identity(&changed[0]), identity(&document["findings"][1]));
    assert_eq!(changed[0]["rust"]["message"], "a different message");
    assert_eq!(diff.len(), 1, "{diff:?}");
}

#[test]
fn a_changed_delta_makes_the_comparison_expect_the_new_value() {
    let (_, document, deltas) =
        delta_fixture("changed", "set = { message = \"reviewed wording\" }\n");
    let mut got = document.clone();
    got["findings"][0]["message"] = json!("reviewed wording");
    assert!(compare_run("normal", "issue-254", &deltas, got).is_empty());
    // The golden wording no longer matches: only the targeted finding differs.
    let diff = compare_run("normal", "issue-254", &deltas, document.clone());
    let changed = diff["changed"].as_array().unwrap();
    assert_eq!(changed.len(), 1);
    assert_eq!(identity(&changed[0]), identity(&document["findings"][0]));
    assert_eq!(diff.len(), 1, "{diff:?}");
}

/// A `document` delta for `issue-254` at `normal` that names no finding.
fn document_delta(extra: &str) -> Vec<toml::Table> {
    let source = format!(
        "[[delta]]\ninput = \"issue-254\"\nprofile = \"normal\"\nkind = \"document\"\nmodes = [\"parity\"]\ndocument = {{ words = 1 }}\n{extra}"
    );
    deltas_for(&source, "parity").unwrap()
}

#[test]
fn a_document_delta_moves_document_facts_without_naming_a_finding() {
    let (_, document) = base_pair();
    let mut got = document.clone();
    got["words"] = json!(1);
    assert!(compare_run("normal", "issue-254", &document_delta(""), got).is_empty());
    // The golden count no longer matches: only the document fact differs.
    let diff = compare_run("normal", "issue-254", &document_delta(""), document);
    assert_eq!(diff["document"], json!({"words": document_words()}));
    assert_eq!(diff.len(), 1, "{diff:?}");
}

#[test]
fn a_document_delta_sets_the_expected_exit_status() {
    let (want, document) = base_pair();
    let mut got = document;
    got["words"] = json!(1);
    let deltas = document_delta("exit_code = 2\n");
    let diff = compare_run("normal", "issue-254", &deltas, got);
    assert_eq!(diff["exit"], want["exit_code"]);
    assert_eq!(diff.len(), 1, "{diff:?}");
}

fn document_words() -> Value {
    base_pair().1["words"].clone()
}

#[test]
fn a_changed_delta_clears_the_keys_it_lists() {
    let (_, document, deltas) = delta_fixture("changed", "clear = [\"replacement\"]\n");
    let mut got = document;
    got["findings"][0]["replacement"] = Value::Null;
    assert!(compare_run("normal", "issue-254", &deltas, got).is_empty());
}

#[test]
#[should_panic(expected = "both as a value and in `clear`")]
fn a_changed_delta_refuses_a_key_it_both_sets_and_clears() {
    let (_, document, deltas) = delta_fixture(
        "changed",
        "set = { message = \"x\" }\nclear = [\"message\"]\n",
    );
    compare_run("normal", "issue-254", &deltas, document);
}

#[test]
#[should_panic(expected = "unknown finding key")]
fn a_changed_delta_refuses_to_clear_an_unknown_key() {
    let (_, document, deltas) = delta_fixture("changed", "clear = [\"no_such_key\"]\n");
    compare_run("normal", "issue-254", &deltas, document);
}

/// An `added` delta for `issue-254` at `normal`: the golden's first finding, moved to a new
/// line, with `clear` listing keys the TOML table cannot hold as null.
fn added_with_clear(clear: &str) -> (Value, Value, Vec<toml::Table>) {
    let (_, document) = base_pair();
    let mut finding = document["findings"][0].clone();
    finding["line"] = json!(999);
    let table: toml::Table = serde_json::from_value(json!({
        "rule_id": finding["rule_id"],
        "category": finding["category"],
        "severity": finding["severity"],
        "line": 999,
        "column": finding["column"],
        "matched_text": finding["matched_text"],
        "message": finding["message"],
        "ai_signal": finding["ai_signal"],
        "end_line": 999,
        "end_column": 1,
        "span": {"start": 0, "end": 1},
    }))
    .unwrap();
    let source = format!(
        "[[delta]]\ninput = \"issue-254\"\nprofile = \"normal\"\nkind = \"added\"\nmodes = [\"parity\"]\nclear = {clear}\n[delta.finding]\n{table}"
    );
    let mut got = document.clone();
    finding["end_line"] = json!(999);
    finding["end_column"] = json!(1);
    finding["span"] = json!({"start": 0, "end": 1});
    finding["replacement"] = Value::Null;
    got["findings"].as_array_mut().unwrap().push(finding);
    (document, got, deltas_for(&source, "parity").unwrap())
}

#[test]
fn an_added_delta_clears_the_keys_it_lists() {
    let (_, got, deltas) = added_with_clear("[\"replacement\"]");
    let diff = compare_run("normal", "issue-254", &deltas, got);
    assert!(diff.is_empty(), "{diff:?}");
}

#[test]
#[should_panic(expected = "both as a value and in `clear`")]
fn an_added_delta_refuses_a_key_it_both_holds_and_clears() {
    let (document, _, deltas) = added_with_clear("[\"message\"]");
    compare_run("normal", "issue-254", &deltas, document);
}

#[test]
#[should_panic(expected = "unknown finding key")]
fn an_added_delta_refuses_to_clear_an_unknown_key() {
    let (document, _, deltas) = added_with_clear("[\"no_such_key\"]");
    compare_run("normal", "issue-254", &deltas, document);
}

/// A `document` delta for `issue-254` at `normal` whose `categories` is a table keyed by
/// category name.
fn categories_delta(table: &str) -> Vec<toml::Table> {
    let source = format!(
        "[[delta]]\ninput = \"issue-254\"\nprofile = \"normal\"\nkind = \"document\"\nmodes = [\"parity\"]\n[delta.document.categories]\n{table}\n"
    );
    deltas_for(&source, "parity").unwrap()
}

#[test]
fn a_keyed_categories_table_merges_into_the_recorded_entry() {
    let (_, document) = base_pair();
    let name = document["categories"][0]["category"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut got = document.clone();
    got["categories"][0]["findings"] = json!(99);
    let deltas = categories_delta(&format!("\"{name}\" = {{ findings = 99 }}"));
    let diff = compare_run("normal", "issue-254", &deltas, got);
    assert!(diff.is_empty(), "{diff:?}");
}

#[test]
#[should_panic(expected = "unknown category")]
fn a_keyed_categories_table_refuses_an_unknown_category() {
    let (_, document) = base_pair();
    compare_run(
        "normal",
        "issue-254",
        &categories_delta("zzz = { findings = 1 }"),
        document,
    );
}

#[test]
fn a_keyed_categories_table_clears_a_budget() {
    let (want, document) = base_pair();
    let name = want["document"]["categories"][1]["category"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(want["document"]["categories"][1]["budget"].is_number());
    let mut got = document.clone();
    got["categories"][1]["budget"] = Value::Null;
    let deltas = categories_delta(&format!("\"{name}\" = {{ clear = [\"budget\"] }}"));
    let diff = compare_run("normal", "issue-254", &deltas, got);
    assert!(diff.is_empty(), "{diff:?}");
}

/// A malformed keyed category patch is refused before any patch applies, in a document
/// delta and in a run delta alike. The refusal names the problem.
#[rstest]
#[case::clear_is_a_string("{ clear = \"budget\" }", "clear")]
#[case::clear_holds_a_number("{ clear = [1] }", "clear")]
#[case::clear_score("{ clear = [\"score\"] }", "clears only")]
#[case::unknown_key("{ nope = 1 }", "unknown key")]
#[case::set_and_clear("{ budget = 1.0, clear = [\"budget\"] }", "both")]
#[case::patch_is_a_number("1", "not a table")]
fn a_malformed_category_patch_is_an_error(
    #[case] patch: &str,
    #[case] error: &str,
    #[values("document", "run")] place: &str,
) {
    let table = if place == "document" {
        "[delta.document.categories]"
    } else {
        "[delta.run]\ngroup = \"g\"\n[delta.run.summary.categories]"
    };
    let source = format!(
        "[[delta]]\ninput = \"issue-254\"\nprofile = \"normal\"\nkind = \"document\"\nmodes = [\"parity\"]\n{table}\na = {patch}\n"
    );
    let err = deltas_for(&source, "policy").unwrap_err();
    assert!(err.contains(error), "{error}: {err}");
}

/// Every entry is checked before the mode filter, so a parity-only delta is refused in a
/// policy run too. The refusal names the key and the delta.
#[rstest]
#[case::clear_is_a_table(
    "kind = \"changed\"\nrule_id = \"a\"\nline = 1\ncolumn = 1\nclear = { replacement = true }",
    "clear"
)]
#[case::clear_holds_a_number(
    "kind = \"changed\"\nrule_id = \"a\"\nline = 1\ncolumn = 1\nclear = [\"replacement\", 1]",
    "clear"
)]
#[case::document_with_rule_id("kind = \"document\"\nrule_id = \"a\"", "rule_id")]
#[case::document_with_line("kind = \"document\"\nline = 3", "line")]
#[case::document_with_column("kind = \"document\"\ncolumn = 1", "column")]
#[case::document_with_finding("kind = \"document\"\nfinding = {}", "finding")]
#[case::document_with_set("kind = \"document\"\nset = {}", "set")]
#[case::document_with_clear("kind = \"document\"\nclear = []", "clear")]
#[case::unknown_kind("kind = \"moved\"", "moved")]
#[case::misspelled_clear(
    "kind = \"changed\"\nrule_id = \"a\"\nline = 1\ncolumn = 1\ncleer = [\"replacement\"]",
    "cleer"
)]
#[case::changed_without_a_change(
    "kind = \"changed\"\nrule_id = \"a\"\nline = 1\ncolumn = 1",
    "set"
)]
#[case::changed_with_empty_lists(
    "kind = \"changed\"\nrule_id = \"a\"\nline = 1\ncolumn = 1\nset = {}\nclear = []",
    "set"
)]
#[case::unknown_key(
    "kind = \"removed\"\nrule_id = \"a\"\nline = 1\ncolumn = 1\nreasn = \"typo\"",
    "reasn"
)]
#[case::document_findings("kind = \"document\"\ndocument = { findings = [] }", "findings")]
#[case::clear_span(
    "kind = \"changed\"\nrule_id = \"a\"\nline = 1\ncolumn = 1\nclear = [\"span\"]",
    "span"
)]
#[case::clear_end_line(
    "kind = \"changed\"\nrule_id = \"a\"\nline = 1\ncolumn = 1\nclear = [\"end_line\"]",
    "end_line"
)]
#[case::clear_end_column(
    "kind = \"added\"\nfinding = {}\nclear = [\"end_column\"]",
    "end_column"
)]
#[case::set_is_a_list(
    "kind = \"changed\"\nrule_id = \"a\"\nline = 1\ncolumn = 1\nset = [\"replacement\"]",
    "set"
)]
#[case::finding_is_a_list("kind = \"added\"\nfinding = []", "finding")]
#[case::document_is_a_list("kind = \"document\"\ndocument = []", "document")]
#[case::set_and_clear_overlap(
    "kind = \"changed\"\nrule_id = \"a\"\nline = 1\ncolumn = 1\nset = { message = \"x\" }\nclear = [\"message\"]",
    "message"
)]
#[case::set_typo(
    "kind = \"changed\"\nrule_id = \"a\"\nline = 1\ncolumn = 1\nset = { note_text = \"x\" }",
    "note_text"
)]
#[case::finding_typo("kind = \"added\"\nfinding = { rule = \"a\" }", "rule")]
#[case::document_typo(
    "kind = \"document\"\ndocument = { category_scores = [] }",
    "category_scores"
)]
fn deltas_for_refuses_a_malformed_delta(
    #[case] body: &str,
    #[case] key: &str,
    #[values("parity", "policy")] mode: &str,
) {
    let source = format!(
        "[[delta]]\ninput = \"issue-254\"\nprofile = \"normal\"\nmodes = [\"parity\"]\n{body}\n"
    );
    let refusal = deltas_for(&source, mode).unwrap_err();
    assert!(refusal.contains(key), "{refusal}");
    assert!(refusal.contains("issue-254"), "{refusal}");
}

#[rstest]
#[case::document_input(
    "input = \"issue-25x\"\nprofile = \"normal\"\nkind = \"document\"",
    "issue-25x"
)]
#[case::finding_input(
    "input = \"issue-25x\"\nprofile = \"normal\"\nkind = \"removed\"\nrule_id = \"a\"\nline = 1\ncolumn = 1",
    "issue-25x"
)]
#[case::profile("input = \"issue-254\"\nprofile = \"lax\"\nkind = \"document\"", "lax")]
fn deltas_for_refuses_an_unknown_target(#[case] body: &str, #[case] name: &str) {
    let source = format!("[[delta]]\nmodes = [\"parity\"]\n{body}\n");
    let refusal = deltas_for(&source, "parity").unwrap_err();
    assert!(refusal.contains(name), "{refusal}");
}
