//! The directive rewrite never changes what another directive suppresses.
//!
//! A removed id is deleted and a renamed id is qualified. The 3.0 engine then reads the
//! rewritten document. The reference reads the same document with each removed directive
//! kept as an empty comment and each renamed id qualified, which is the layout the 2.x
//! directives had. Both sides must report the same findings, so the rewrite widens and
//! narrows no suppression, wherever the directives sit.
use std::path::PathBuf;

use proptest::prelude::*;
use proptest::test_runner::RngSeed;
use serde_json::{Value, json};
use slopvac_engine::{Engine, Input, Settings};
use slopvac_migrate::{RenameTable, rewrite_directives};
use slopvac_model::{GenreRef, GenreResult, GenreSource, NonEmptyString, PluginId};
use slopvac_rules::{CompileOptions, RuleSet};

fn rule(id: &str, token: &str) -> Value {
    json!({
        "id": id, "name": "n", "message": "Found {match}.", "severity": "warning",
        "match": {"kind": "tokens", "tokens": [token]},
        "citation": {"source": "s"},
        "exceptions": [{"name": "ok"}]
    })
}

#[expect(clippy::unwrap_used, reason = "test helper: a panic is a failed test")]
fn engine() -> Engine {
    let category = json!({
        "schema_version": 3, "id": "cat", "title": "t", "description": "d",
        "rules": [rule("one", "alpha"), rule("two", "beta")]
    });
    let set = RuleSet::from_sources(
        &PluginId::new("core").unwrap(),
        vec![(PathBuf::from("cat.json"), category.to_string())],
        &CompileOptions::default(),
    )
    .unwrap();
    let settings = Settings::new(
        NonEmptyString::new("normal").unwrap(),
        GenreResult {
            id: GenreRef::new("reference").unwrap(),
            source: GenreSource::Default,
            reasons: Vec::new(),
        },
    );
    Engine::new(vec![set], settings).unwrap()
}

/// `cat.one` is renamed into `core`, `cat.gone` is removed, and `core:cat.two` is already a
/// 3.0 id that the rewrite leaves alone.
#[expect(clippy::unwrap_used, reason = "test helper: a panic is a failed test")]
fn table() -> RenameTable {
    RenameTable::parse(
        "[rules]\n\"cat.one\" = \"core:cat.one\"\n[categories]\n[removed]\nrules = [\"cat.gone\"]\n",
    )
    .unwrap()
}

const EMPTY: &str = "<!-- -->";

#[derive(Debug, Clone, Copy)]
enum Dir {
    Gone,
    Renamed,
    Plain,
    Invalid,
}

impl Dir {
    /// The directive as written in 2.x, and as the 3.0 engine reads it before the rewrite.
    fn forms(self) -> (String, String) {
        let allow = |id: &str| format!("<!-- slopvac-allow: rule={id} reason=ok -->");
        match self {
            Self::Gone => (allow("cat.gone"), EMPTY.to_owned()),
            Self::Renamed => (allow("cat.one"), allow("core:cat.one")),
            Self::Plain => (allow("core:cat.two"), allow("core:cat.two")),
            Self::Invalid => {
                let both = "<!-- slopvac-allow: rule=cat.one\nreason=ok -->".to_owned();
                (both.clone(), both)
            }
        }
    }
}

#[derive(Debug, Clone)]
enum Chunk {
    Text(&'static str),
    Blank,
    Alone(Dir),
    After(&'static str, Dir),
    Adjacent(Dir, Dir),
    Fenced(Dir),
    Span(Dir),
}

impl Chunk {
    /// The lines of the chunk as `(written, reference)`.
    fn forms(&self) -> (String, String) {
        match self {
            Self::Text(t) => ((*t).to_owned(), (*t).to_owned()),
            Self::Blank => (String::new(), String::new()),
            Self::Alone(d) => d.forms(),
            Self::After(t, d) => {
                let (w, r) = d.forms();
                (format!("{t} {w}"), format!("{t} {r}"))
            }
            Self::Adjacent(a, b) => {
                let (aw, ar) = a.forms();
                let (bw, br) = b.forms();
                (format!("{aw}{bw}"), format!("{ar}{br}"))
            }
            Self::Fenced(d) => {
                let (w, _) = d.forms();
                let both = format!("```\n{w}\n```");
                (both.clone(), both)
            }
            Self::Span(d) => {
                let (w, _) = d.forms();
                let both = format!("`{w}` alpha");
                (both.clone(), both)
            }
        }
    }
}

fn dir() -> impl Strategy<Value = Dir> {
    prop_oneof![
        Just(Dir::Gone),
        Just(Dir::Renamed),
        Just(Dir::Plain),
        Just(Dir::Invalid)
    ]
}

fn text() -> impl Strategy<Value = &'static str> {
    prop_oneof![
        Just("alpha"),
        Just("beta"),
        Just("alpha beta"),
        Just("plain words"),
        Just("| alpha | beta |"),
        Just("- alpha"),
    ]
}

fn chunk() -> impl Strategy<Value = Chunk> {
    prop_oneof![
        text().prop_map(Chunk::Text),
        Just(Chunk::Blank),
        dir().prop_map(Chunk::Alone),
        (text(), dir()).prop_map(|(t, d)| Chunk::After(t, d)),
        (dir(), dir()).prop_map(|(a, b)| Chunk::Adjacent(a, b)),
        dir().prop_map(Chunk::Fenced),
        dir().prop_map(Chunk::Span),
    ]
}

#[expect(clippy::unwrap_used, reason = "test helper: a panic is a failed test")]
fn findings(source: &str) -> Vec<(String, usize)> {
    let doc = engine().lint(&Input::markdown("a.md", source)).unwrap();
    let mut out: Vec<(String, usize)> = doc
        .findings
        .iter()
        .map(|f| (f.rule_id().to_string(), f.start().line()))
        .collect();
    out.sort();
    out
}

fn join(chunks: &[String], nl: &str) -> String {
    let mut out = chunks.join("\n").replace('\n', nl);
    out.push_str(nl);
    out
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 256,
        rng_seed: RngSeed::Fixed(0x51_0b_5a_c0),
        ..ProptestConfig::default()
    })]

    #[test]
    fn nightly_the_rewrite_changes_no_suppression_target(
        chunks in prop::collection::vec(chunk(), 1..8),
        crlf in any::<bool>(),
    ) {
        let nl = if crlf { "\r\n" } else { "\n" };
        let (written, reference): (Vec<String>, Vec<String>) =
            chunks.iter().map(Chunk::forms).unzip();
        let old = join(&written, nl);
        let before = join(&reference, nl);
        let (new, _) = rewrite_directives(&old, &table());
        prop_assert_eq!(findings(&new), findings(&before), "old: {:?}\nnew: {:?}", old, new);
    }
}

/// The layouts that earlier reviews found, kept as plain cases.
#[test]
fn the_reviewed_layouts_keep_their_targets() {
    let gone = Dir::Gone.forms().0;
    let two = Dir::Plain.forms().0;
    for old in [
        format!("alpha\n{gone}\nbeta\n"),
        format!("{gone}\n{two}\nalpha beta\n"),
        format!("{two} {gone}\nbeta\n"),
        format!("alpha {gone}\nbeta\n"),
        format!("{gone}{two}\nalpha\nbeta\n"),
    ] {
        let reference = old.replace(&gone, EMPTY);
        let (new, _) = rewrite_directives(&old, &table());
        assert_eq!(findings(&new), findings(&reference), "{old:?} -> {new:?}");
    }
}

/// A guard for two directives with no gap, one removed and one that the engine reads as
/// invalid. It passes without the fix; the sequences above carry the saved seed.
#[test]
fn an_adjacent_removed_and_invalid_directive_keep_their_targets() {
    let (gone, _) = Dir::Gone.forms();
    let (invalid, _) = Dir::Invalid.forms();
    let old = format!("{gone}{invalid}\nalpha beta\n");
    let reference = old.replace(&gone, EMPTY);
    let (new, _) = rewrite_directives(&old, &table());
    assert_eq!(findings(&new), findings(&reference), "{old:?} -> {new:?}");
}
