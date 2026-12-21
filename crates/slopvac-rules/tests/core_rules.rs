//! The shipped core rules, converted from the 2.x files (`crates/slopvac-plugin-loader/core/categories`, written by
//! `fixtures/generate.py`), load, compile and match like the Python reference.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![allow(
    clippy::allow_attributes_without_reason,
    reason = "TEMPORARY: burn-down in slopvac-8l4.3.50"
)]
#![allow(clippy::single_range_in_vec_init, clippy::cast_possible_truncation)]

mod common;

use std::path::PathBuf;

use common::{generated, manifest, published};
use serde_json::Value;
use slopvac_model::{PackId, RuleId};
use slopvac_rules::{CompileOptions, MatchKind, RuleSet, Scope, category_schema};

fn core_dir() -> PathBuf {
    manifest().join("../slopvac-plugin-loader/core/categories")
}

/// The options of the embedded core load that matter here: its patterns are trusted, so the
/// refusal of one-step scans skips them, as it skips every load of `Source::Core`. They match on
/// the JIT, as the binary does; the lint parity test `jit_parity_tests` compares it with the
/// interpreter.
fn trusted() -> CompileOptions {
    CompileOptions {
        trusted_patterns: true,
        jit: true,
        ..CompileOptions::default()
    }
}

fn core() -> RuleSet {
    RuleSet::load_dir(&PackId::new("core").unwrap(), &core_dir(), &trusted())
        .unwrap_or_else(|e| panic!("core rules must load:\n{e}"))
}

/// The embedded core load skips the example check (`CompileOptions::skip_example_check`),
/// because the binary compiles the core in. This test runs that check on the same files, so it
/// is the one that keeps every core `bad` example matching and every `good` one clean.
#[test]
fn every_core_example_agrees_with_its_pattern() {
    let checked = RuleSet::load_dir(&PackId::new("core").unwrap(), &core_dir(), &trusted())
        .unwrap_or_else(|e| panic!("a core example disagrees with its pattern:\n{e}"));
    // Counted from the JSON, not through the loader, so a rule the loader drops shows here.
    let in_files: usize = std::fs::read_dir(core_dir())
        .unwrap()
        .map(|entry| {
            let text = std::fs::read_to_string(entry.unwrap().path()).unwrap();
            let doc: Value = serde_json::from_str(&text).unwrap();
            doc["rules"].as_array().map_or(0, Vec::len)
        })
        .sum();
    assert_eq!(checked.len(), in_files);
}

/// The ids in `docs/contract/compat/removed-rules.toml`: 2.x rules the YAML keeps and the
/// 3.0 catalogue drops.
fn removed_rule_ids() -> Vec<String> {
    let path = manifest().join("../../docs/contract/compat/removed-rules.toml");
    let table: toml::Table = std::fs::read_to_string(path).unwrap().parse().unwrap();
    table["rules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap().to_owned())
        .collect()
}

/// Rule counts read straight from the rule YAML on disk, independent of every loader, with
/// the removed rules left out. A rule starts at a two-space `- id:` line and a judgement
/// rule has a four-space `kind: judgement` line. Rule ids are `<category>.<name>`, where the
/// category is the file's top-level `id:`.
fn yaml_counts() -> (usize, usize) {
    let dir = manifest().join("../../packages/slopvac-lint/src/slopvac/rules");
    let removed = removed_rule_ids();
    let (mut rules, mut judgement) = (0, 0);
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "yml") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let category = text
            .lines()
            .find_map(|l| l.strip_prefix("id: "))
            .unwrap()
            .trim()
            .trim_matches('"');
        // The rule the lines below belong to is retired.
        let mut retired = false;
        for line in text.lines() {
            if let Some(name) = line.strip_prefix("  - id: ") {
                let full = format!("{category}.{}", name.trim().trim_matches('"'));
                retired = removed.contains(&full);
                rules += usize::from(!retired);
            }
            judgement += usize::from(!retired && line == "    kind: judgement");
        }
    }
    (rules, judgement)
}

fn no_spans() -> Vec<std::ops::Range<usize>> {
    Vec::new()
}

fn id(text: &str) -> RuleId {
    RuleId::new(text).unwrap()
}

#[test]
fn every_core_category_file_validates_against_both_schemas() {
    let published = published("category.schema.json", None);
    let generated = generated(&category_schema());
    let mut n = 0;
    for path in common::instances(&core_dir()) {
        let value = common::load(&path);
        assert!(published.is_valid(&value), "published: {}", path.display());
        assert!(generated.is_valid(&value), "generated: {}", path.display());
        n += 1;
    }
    assert_eq!(n, 27);
}

#[test]
fn the_core_pack_loads_every_category_and_rule() {
    let set = core();
    assert_eq!(set.categories().len(), 27);
    let (rules, judgement) = yaml_counts();
    assert!(rules > 0, "the YAML files must be found");
    assert_eq!(set.len(), rules);
    assert_eq!(set.rules().count(), rules);
    assert_eq!(set.rules_of_kind(MatchKind::Judgement).count(), judgement);
}

#[test]
fn rules_are_counted_by_kind() {
    let set = core();
    let count = |k| set.rules_of_kind(k).count();
    // 111 + 18 + 17 lexical rules; the rest carry no pattern.
    assert_eq!(count(MatchKind::Pattern), 111);
    assert_eq!(count(MatchKind::Substitution), 18);
    assert_eq!(count(MatchKind::Tokens), 17);
    let mixed = set
        .get(&id("core:prose-scope.mixed-content-types"))
        .expect("the mixed content types rule loads");
    assert_eq!(mixed.kind(), MatchKind::Judgement);
    assert_eq!(count(MatchKind::Metric), 13);
    assert_eq!(count(MatchKind::Structure), 1);
    assert_eq!(count(MatchKind::Vocabulary), 4);
    assert_eq!(count(MatchKind::Capitalization), 0);
}

#[test]
fn only_lexical_rules_carry_a_matcher() {
    let set = core();
    for rule in set.rules() {
        let lexical = matches!(
            rule.kind(),
            MatchKind::Tokens | MatchKind::Pattern | MatchKind::Substitution
        );
        assert_eq!(rule.matcher().is_some(), lexical, "{}", rule.id());
    }
}

#[test]
fn a_rule_is_found_by_its_qualified_id() {
    let set = core();
    let rule = set.get(&id("core:ai-residue.chat-leakage")).unwrap();
    assert_eq!(rule.category().as_str(), "ai-residue");
    assert_eq!(rule.rule().id.as_str(), "chat-leakage");
    assert!(rule.file().ends_with("ai-residue.json"));
    assert!(rule.line().is_some_and(|l| l > 1));
    assert!(set.get(&id("core:ai-residue.nope")).is_none());
    assert!(set.get(&id("other:ai-residue.chat-leakage")).is_none());
}

#[test]
fn rules_are_filtered_by_scope() {
    let set = core();
    let headings = set.rules_in_scope(Scope::Heading).collect::<Vec<_>>();
    assert!(
        headings
            .iter()
            .any(|r| r.id().local() == "ai-tells-formatting.title-case-heading")
    );
    assert!(headings.iter().all(|r| r.rule().scope == Scope::Heading));
}

#[test]
fn a_loaded_rule_reports_its_match_spans() {
    let set = core();
    let rule = set.get(&id("core:ai-residue.chat-leakage")).unwrap();
    // "As an AI" starts at byte 0; the leading text is two bytes of "é".
    assert_eq!(rule.find_all("As an AI, hello.").unwrap(), [0..8]);
    assert_eq!(rule.find_all("é As an AI").unwrap(), [3..11]);
    assert_eq!(rule.find_all("Nothing here.").unwrap(), no_spans());
}

#[test]
fn a_rule_without_a_pattern_has_no_spans() {
    let set = core();
    let judgement = set.rules_of_kind(MatchKind::Judgement).next().unwrap();
    assert_eq!(judgement.find_all("anything").unwrap(), no_spans());
}

/// Python reports code point offsets; the Rust matcher reports bytes.
fn byte_offsets(text: &str) -> Vec<usize> {
    let mut at: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
    at.push(text.len());
    at
}

fn parity() -> Value {
    let text =
        std::fs::read_to_string(manifest().join("tests/fixtures/pattern-parity.json")).unwrap();
    serde_json::from_str(&text).unwrap()
}

/// Python's caseless matching folds U+0130 (İ) and U+0131 (ı) onto `i` and `I`; PCRE2 does
/// not. For a text that holds either, the expected spans are the generator's "inert" spans:
/// Python's own spans with both characters swapped for caseless letters. Nothing else may
/// differ. `fixtures/divergences.md` records it.
fn has_dotted_i(text: &str) -> bool {
    text.contains(['\u{130}', '\u{131}'])
}

/// Rule, text index, expected spans and the Rust spans, for a pair that differs.
type Difference = (String, usize, Vec<(usize, usize)>, Vec<(usize, usize)>);

fn spans_at(
    hits: &serde_json::Map<String, Value>,
    index: usize,
    at: &[usize],
) -> Vec<(usize, usize)> {
    hits.get(&index.to_string())
        .map(|v| {
            v.as_array()
                .unwrap()
                .iter()
                .map(|p| {
                    (
                        at[p[0].as_u64().unwrap() as usize],
                        at[p[1].as_u64().unwrap() as usize],
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

const SHARDS: usize = 4;
const LEXICAL_RULES: usize = 146;
/// Per-shard floor of pairs that depend on İ/ı folding (measured 33, 27, 44, 48; sum 140).
const FOLDED_FLOOR: [usize; SHARDS] = [30, 25, 40, 45];

/// The half-open range of lexical rules a shard compares; the ranges are disjoint and cover
/// `0..total`.
fn shard_range(shard: usize, total: usize) -> std::ops::Range<usize> {
    total * shard / SHARDS..total * (shard + 1) / SHARDS
}

/// Compares one slice of the lexical rules against every corpus text. Shards are separate
/// tests so that nextest schedules them in its own slots.
fn compare_shard(shard: usize) {
    let set = core();
    let doc = parity();
    let texts: Vec<&str> = doc["texts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t.as_str().unwrap())
        .collect();
    let offsets: Vec<Vec<usize>> = texts.iter().map(|t| byte_offsets(t)).collect();
    let expected = doc["spans"].as_object().unwrap();
    let inert = doc["inert"].as_object().unwrap();
    let mut rules = 0;
    let mut compared = 0;
    let mut folded = 0;
    let mut differing: Vec<Difference> = Vec::new();
    let lexical: Vec<_> = set.rules().filter(|r| r.matcher().is_some()).collect();
    for rule in &lexical[shard_range(shard, lexical.len())] {
        let python_id = rule.id().local().to_owned();
        let object = |map: &'_ serde_json::Map<String, Value>| {
            map.get(&python_id)
                .unwrap_or_else(|| panic!("no Python spans for {python_id}"))
                .as_object()
                .unwrap()
                .clone()
        };
        let (hits, inert_hits) = (object(expected), object(inert));
        rules += 1;
        for (index, text) in texts.iter().enumerate() {
            let at = &offsets[index];
            let dotted = has_dotted_i(text);
            let want = spans_at(if dotted { &inert_hits } else { &hits }, index, at);
            let got: Vec<(usize, usize)> = rule
                .find_all(text)
                .unwrap()
                .into_iter()
                .map(|r| (r.start, r.end))
                .collect();
            compared += 1;
            if dotted && want != spans_at(&hits, index, at) {
                folded += 1;
            }
            if got != want {
                differing.push((python_id.clone(), index, want, got));
            }
        }
    }
    assert!(rules > 0, "shard {shard} compares no rules");
    assert_eq!(compared, rules * texts.len());
    assert!(
        differing.is_empty(),
        "{} differing (rule, text) pairs, first: {:#?}",
        differing.len(),
        differing.iter().take(5).collect::<Vec<_>>()
    );
    // The recorded divergence is real: if it disappears, delete it here and from the docs.
    // Each shard keeps its own floor, so the four together hold at least 100 such pairs.
    assert!(
        folded >= FOLDED_FLOOR[shard],
        "shard {shard}: {folded} pairs depend on İ/ı folding, floor {}",
        FOLDED_FLOOR[shard]
    );
}

#[test]
fn the_corpus_shards_cover_every_lexical_rule_once() {
    let set = core();
    let doc = parity();
    let expected = doc["spans"].as_object().unwrap();
    let total = set.rules().filter(|r| r.matcher().is_some()).count();
    assert_eq!(total, LEXICAL_RULES);
    let mut seen = vec![0; total];
    for &shard in REGISTERED {
        for i in shard_range(shard, total) {
            seen[i] += 1;
        }
    }
    assert!(seen.iter().all(|&n| n == 1), "shards overlap or miss rules");
    let python_matches: usize = expected
        .values()
        .flat_map(|hits| hits.as_object().unwrap().values())
        .map(|spans| spans.as_array().unwrap().len())
        .sum();
    assert!(
        python_matches > 500,
        "the corpus exercises the patterns: {python_matches}"
    );
    assert!(
        expected
            .values()
            .all(|hits| !hits.as_object().unwrap().is_empty()),
        "every rule must match at least one corpus text"
    );
}

/// One declaration registers each `corpus_shard_matches_python` case and the `REGISTERED`
/// list the coverage test reads, so a scheduled shard is always counted: a repeated or missing
/// index fails the coverage test.
macro_rules! corpus_shards {
    ($($name:ident = $shard:literal),+ $(,)?) => {
        const REGISTERED: &[usize] = &[$($shard),+];

        #[rstest::rstest]
        $(#[case::$name($shard)])+
        fn corpus_shard_matches_python(#[case] shard: usize) {
            compare_shard(shard);
        }
    };
}

corpus_shards!(shard_0 = 0, shard_1 = 1, shard_2 = 2, shard_3 = 3);
