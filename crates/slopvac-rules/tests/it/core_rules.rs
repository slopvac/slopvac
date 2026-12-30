//! The shipped core rules (`crates/slopvac-plugin-loader/core/categories`, written by
//! `scripts/contract/convert_rules_v2_to_v3.py`) load and compile, and their examples agree with their patterns.
//! `token_spans.rs` pins the spans they find in the covering texts, and `nightly_full_corpus` here pins them in every text
//! of `fixtures/pattern-parity.json`. Nextest excludes this binary from pull request runs.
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

use crate::common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use common::{generated, manifest, published, spans, texts};
use serde_json::Value;
use slopvac_model::{PluginId, RuleId};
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
    RuleSet::load_dir(&PluginId::new("core").unwrap(), &core_dir(), &trusted())
        .unwrap_or_else(|e| panic!("core rules must load:\n{e}"))
}

/// The embedded core load skips the example check (`CompileOptions::skip_example_check`),
/// because the binary compiles the core in. This test runs that check on the same files, so it
/// is the one that keeps every core `bad` example matching and every `good` one clean.
#[test]
fn nightly_every_core_example_agrees_with_its_pattern() {
    let checked = RuleSet::load_dir(&PluginId::new("core").unwrap(), &core_dir(), &trusted())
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
    let dir = manifest().join("../../tests/fixtures/rules-2x");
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
    // The 3.x-only rules that the converter appends (scripts/contract/v3_added_rules.json).
    let added = manifest().join("../../scripts/contract/v3_added_rules.json");
    let added: Value = serde_json::from_str(&std::fs::read_to_string(added).unwrap()).unwrap();
    for entry in added.as_object().unwrap().values() {
        rules += 1;
        judgement += usize::from(entry["rule"]["kind"] == "judgement");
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
fn heavy_every_core_category_file_validates_against_both_schemas() {
    let published = published("category.schema.json", None);
    let generated = generated(&category_schema());
    let mut n = 0;
    for path in common::instances(&core_dir()) {
        let value = common::load(&path);
        assert!(published.is_valid(&value), "published: {}", path.display());
        assert!(generated.is_valid(&value), "generated: {}", path.display());
        n += 1;
    }
    assert_eq!(n, 26);
}

/// Compares with the recorded 2.x rule YAML (`tests/fixtures/rules-2x`, from the `slopvac-2x-oracle-final` tag).
#[test]
fn heavy_the_core_plugin_loads_every_category_and_rule() {
    let set = core();
    assert_eq!(set.categories().len(), 26);
    let (rules, judgement) = yaml_counts();
    assert!(rules > 0, "the YAML files must be found");
    assert_eq!(set.len(), rules);
    assert_eq!(set.rules().count(), rules);
    assert_eq!(set.rules_of_kind(MatchKind::Judgement).count(), judgement);
}

#[test]
fn heavy_rules_are_counted_by_kind() {
    let set = core();
    let count = |k| set.rules_of_kind(k).count();
    // 112 + 18 + 16 lexical rules; the rest carry no pattern.
    assert_eq!(count(MatchKind::Pattern), 112);
    assert_eq!(count(MatchKind::Substitution), 18);
    assert_eq!(count(MatchKind::Tokens), 16);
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
fn nightly_only_lexical_rules_carry_a_matcher() {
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
fn nightly_a_rule_is_found_by_its_qualified_id() {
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
fn nightly_rules_are_filtered_by_scope() {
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
fn nightly_a_loaded_rule_reports_its_match_spans() {
    let set = core();
    let rule = set.get(&id("core:ai-residue.chat-leakage")).unwrap();
    // "As an AI" starts at byte 0; the leading text is two bytes of "é".
    assert_eq!(rule.find_all("As an AI, hello.").unwrap(), [0..8]);
    assert_eq!(rule.find_all("é As an AI").unwrap(), [3..11]);
    assert_eq!(rule.find_all("Nothing here.").unwrap(), no_spans());
}

#[test]
fn nightly_a_rule_without_a_pattern_has_no_spans() {
    let set = core();
    let judgement = set.rules_of_kind(MatchKind::Judgement).next().unwrap();
    assert_eq!(judgement.find_all("anything").unwrap(), no_spans());
}

/// The spans of every lexical core rule in every text of the parity corpus, pinned as one
/// snapshot per rule category, so two rule PRs in different categories touch different files.
/// A category without a finding still pins an empty snapshot, and the committed snapshots must
/// name exactly the loaded categories, so a category that disappears fails too. It takes about
/// 16 s, so it lives in this binary, which nightly runs and pull requests skip.
#[test]
fn nightly_full_corpus() {
    let texts = texts("pattern-parity.json");
    let set = core();
    let mut by_category: BTreeMap<String, String> = set
        .categories()
        .iter()
        .map(|c| (c.id().as_str().to_owned(), String::new()))
        .collect();
    for line in spans(&set, &texts, 0..texts.len()).lines() {
        let rule = line.split('\t').nth(1).expect("a span line has a rule id");
        let category = rule
            .strip_prefix("core:")
            .and_then(|r| r.split_once('.'))
            .map(|(category, _)| category)
            .expect("a core rule id is core:<category>.<rule>");
        let out = by_category
            .get_mut(category)
            .expect("every finding belongs to a loaded category");
        out.push_str(line);
        out.push('\n');
    }
    for (category, out) in &by_category {
        insta::assert_snapshot!(format!("full_corpus__{category}"), out);
    }
    // After the comparisons, so that insta can still write the snapshot of a new category.
    let pinned: BTreeSet<String> = std::fs::read_dir(manifest().join("tests/it/snapshots"))
        .unwrap()
        .filter_map(|entry| {
            let name = entry.unwrap().file_name().into_string().unwrap();
            let category = name.strip_prefix("it__core_rules__full_corpus__")?;
            category.strip_suffix(".snap").map(str::to_owned)
        })
        .collect();
    assert_eq!(
        pinned,
        by_category.into_keys().collect::<BTreeSet<_>>(),
        "the full_corpus snapshots (left) must name exactly the loaded categories (right)"
    );
}
