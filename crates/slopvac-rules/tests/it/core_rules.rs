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
use std::ops::Range;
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

fn no_spans() -> Vec<Range<usize>> {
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
    assert!(n > 0, "the category files must be found");
}

/// Compares with the recorded 2.x rule YAML (`tests/fixtures/rules-2x`, from the `slopvac-2x-oracle-final` tag).
#[test]
fn heavy_the_core_plugin_loads_every_category_and_rule() {
    let set = core();
    assert_eq!(set.categories().len(), common::instances(&core_dir()).len());
    let (rules, judgement) = yaml_counts();
    assert!(rules > 0, "the YAML files must be found");
    assert_eq!(set.len(), rules);
    assert_eq!(set.rules().count(), rules);
    assert_eq!(set.rules_of_kind(MatchKind::Judgement).count(), judgement);
}

#[test]
fn nightly_only_lexical_rules_and_pattern_metrics_carry_a_matcher() {
    let set = core();
    for rule in set.rules() {
        let counted = matches!(
            &rule.rule().match_,
            slopvac_rules::Match::Metric(m) if m.pattern.is_some()
        );
        let lexical = matches!(
            rule.kind(),
            MatchKind::Tokens | MatchKind::Pattern | MatchKind::Substitution
        );
        assert_eq!(
            rule.matcher().is_some(),
            lexical || counted,
            "{}",
            rule.id()
        );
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

/// The bytes of corpus text each case of `nightly_full_corpus` takes. Without the JIT, as on
/// musl, one case takes about a minute or less.
const SHARD_BYTES: usize = 150_000;

/// Declares the shards of `nightly_full_corpus` once: each line registers an rstest case and
/// adds its id to `SHARDS`, so the corpus cannot be split into a shard that nextest never runs.
/// A new shard takes the next id.
macro_rules! full_corpus_shards {
    ($($case:ident = $shard:literal,)+) => {
        const SHARDS: &[usize] = &[$($shard),+];

        /// The spans of every lexical core rule in every text of the parity corpus, pinned as
        /// one snapshot per rule category and shard, so two rule PRs in different categories
        /// touch different files. Shard 0 pins every category, with or without a finding, so a
        /// category that disappears fails; a later shard pins the categories with a finding in
        /// its texts. The corpus is split because one test over all of it ran past the nextest
        /// timeout without the JIT. It lives in this binary, which nightly runs and pull
        /// requests skip.
        #[rstest::rstest]
        $(#[case::$case($shard)])+
        fn nightly_full_corpus(#[case] shard: usize) {
            pin_full_corpus_shard(shard);
        }
    };
}

// 1.8 MB, one and a half times the corpus at the time of the split.
full_corpus_shards! {
    shard_00 = 0,
    shard_01 = 1,
    shard_02 = 2,
    shard_03 = 3,
    shard_04 = 4,
    shard_05 = 5,
    shard_06 = 6,
    shard_07 = 7,
    shard_08 = 8,
    shard_09 = 9,
    shard_10 = 10,
    shard_11 = 11,
}

/// The text indexes of each of `shards` shards: shard `n` starts at the first text with at
/// least `n * shard_bytes` bytes before it. A boundary depends only on the texts before it, so
/// appending a text moves no other text to another shard's snapshots. A corpus of more than
/// `shards * shard_bytes` bytes is an error, because the last shard would grow without a bound.
fn shard_ranges(
    texts: &[String],
    shards: usize,
    shard_bytes: usize,
) -> Result<Vec<Range<usize>>, String> {
    let mut bytes = 0;
    let bytes_before: Vec<usize> = texts
        .iter()
        .map(|t| {
            let before = bytes;
            bytes += t.len();
            before
        })
        .collect();
    let capacity = shards * shard_bytes;
    if bytes > capacity {
        return Err(format!(
            "the corpus holds {bytes} bytes and the {shards} cases of nightly_full_corpus take \
             {capacity}: add a case to `full_corpus_shards!` in tests/it/core_rules.rs"
        ));
    }
    let start_of = |n: usize| {
        if n == shards {
            texts.len()
        } else {
            bytes_before.partition_point(|&before| before < n * shard_bytes)
        }
    };
    Ok((0..shards).map(|n| start_of(n)..start_of(n + 1)).collect())
}

/// The ranges of the `nightly_full_corpus` cases over `texts`.
fn full_corpus_ranges(texts: &[String]) -> Vec<Range<usize>> {
    shard_ranges(texts, SHARDS.len(), SHARD_BYTES).unwrap_or_else(|e| panic!("{e}"))
}

fn pin_full_corpus_shard(shard: usize) {
    let texts = texts("pattern-parity.json");
    let range = full_corpus_ranges(&texts)[shard].clone();
    let pinned = pinned_categories(shard);
    // Nothing to compare, so the rules are not loaded.
    if shard > 0 && range.is_empty() && pinned.is_empty() {
        return;
    }
    let set = core();
    let mut by_category: BTreeMap<String, String> = category_ids(&set)
        .into_iter()
        .map(|id| (id, String::new()))
        .collect();
    for line in spans(&set, &texts, range).lines() {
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
        // A pinned snapshot whose findings are gone is compared too, so it shows a diff.
        if shard == 0 || !out.is_empty() || pinned.contains(category) {
            insta::assert_snapshot!(format!("full_corpus__{category}__{shard:02}"), out);
        }
    }
}

fn category_ids(set: &RuleSet) -> BTreeSet<String> {
    set.categories()
        .iter()
        .map(|c| c.id().as_str().to_owned())
        .collect()
}

fn snapshot_files() -> Vec<String> {
    std::fs::read_dir(manifest().join("tests/it/snapshots"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect()
}

/// The categories that have a committed `full_corpus` snapshot for `shard`.
fn pinned_categories(shard: usize) -> BTreeSet<String> {
    let suffix = format!("__{shard:02}.snap");
    snapshot_files()
        .iter()
        .filter_map(|name| {
            let name = name.strip_prefix("it__core_rules__full_corpus__")?;
            name.strip_suffix(&suffix).map(str::to_owned)
        })
        .collect()
}

/// The `full_corpus` snapshot files among `files` that no case compares: a file of the unsplit
/// test, of a shard that is not in `shards`, or of a category that is not loaded.
fn orphaned_snapshots(
    files: impl IntoIterator<Item = String>,
    categories: &BTreeSet<String>,
    shards: &[usize],
) -> Vec<String> {
    let compared: BTreeSet<String> = categories
        .iter()
        .flat_map(|category| {
            shards.iter().map(move |shard| {
                format!("it__core_rules__full_corpus__{category}__{shard:02}.snap")
            })
        })
        .collect();
    files
        .into_iter()
        .filter(|file| {
            // A `.snap.new` file is the pending result of a failing case.
            file.starts_with("it__core_rules__full_corpus")
                && std::path::Path::new(file)
                    .extension()
                    .is_some_and(|e| e == "snap")
                && !compared.contains(file)
        })
        .collect()
}

/// The checks of `nightly_full_corpus` that hold for all its cases together.
#[test]
fn nightly_full_corpus_shards_cover_the_corpus_and_every_snapshot() {
    assert!(
        SHARDS.iter().copied().eq(0..SHARDS.len()),
        "the shard ids must count up from 0: {SHARDS:?}"
    );
    let texts = texts("pattern-parity.json");
    assert_eq!(
        full_corpus_ranges(&texts)
            .into_iter()
            .flatten()
            .collect::<Vec<_>>(),
        (0..texts.len()).collect::<Vec<_>>(),
        "the shards must cover every text exactly once"
    );
    let orphaned = orphaned_snapshots(snapshot_files(), &category_ids(&core()), SHARDS);
    assert!(
        orphaned.is_empty(),
        "no case of nightly_full_corpus compares these snapshots; delete them: {orphaned:?}"
    );
}

#[test]
fn nightly_a_corpus_past_the_shard_capacity_asks_for_another_case() {
    let mut texts = vec!["full".to_owned(); 3];
    let at_capacity = shard_ranges(&texts, 3, 4).unwrap();
    assert_eq!(at_capacity, [0..1, 1..2, 2..3]);
    texts.push("tail".to_owned());
    let error = shard_ranges(&texts, 3, 4).unwrap_err();
    assert!(
        error.contains("add a case to `full_corpus_shards!`"),
        "{error}"
    );
    // With one more case, the earlier ranges stay and the new one takes the appended text.
    assert_eq!(
        shard_ranges(&texts, 4, 4).unwrap(),
        [0..1, 1..2, 2..3, 3..4]
    );
}

#[test]
fn nightly_a_stale_or_retired_full_corpus_snapshot_is_orphaned() {
    let categories = BTreeSet::from(["kept".to_owned()]);
    let file = |name: &str| format!("it__core_rules__{name}");
    let orphans = [
        file("full_corpus.snap"),
        file("full_corpus__kept.snap"),
        file("full_corpus__kept__02.snap"),
        file("full_corpus__gone__01.snap"),
    ];
    let compared = [
        file("full_corpus__kept__00.snap"),
        file("full_corpus__kept__01.snap"),
        // A pending snapshot of a failing case, and the snapshot of another test.
        file("full_corpus__kept__01.snap.new"),
        "it__token_spans__token_cover_shard_0.snap".to_owned(),
    ];
    let files = orphans.iter().chain(&compared).cloned();
    assert_eq!(orphaned_snapshots(files, &categories, &[0, 1]), orphans);
}
