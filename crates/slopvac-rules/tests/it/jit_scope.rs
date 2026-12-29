//! Which rule patterns run on the PCRE2 JIT (docs/contract/rules.md, "PCRE2 patterns"). With
//! the JIT asked for, the patterns of every plugin do, where the target has a JIT: a JIT that gives
//! up is redone on the interpreter under its match limit (threat-model.md, X1), and a
//! [`CompileBudget`] can keep a pattern on the interpreter to bound JIT code (X3).
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::path::PathBuf;

use slopvac_model::PluginId;
use slopvac_rules::{BudgetHit, CompileBudget, CompileOptions, LoadErrorKind, RuleSet};
use slopvac_text::Pattern;

fn core_sources() -> Vec<(PathBuf, String)> {
    let dir =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../slopvac-plugin-loader/core/categories");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("read the core categories")
        .map(|e| e.expect("entry").path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    files.sort();
    files
        .into_iter()
        .map(|p| {
            let text = std::fs::read_to_string(&p).expect("read a category file");
            (PathBuf::from(p.file_name().expect("a file name")), text)
        })
        .collect()
}

/// The JIT flag of every lexical matcher of the core files loaded as `plugin`, with the JIT
/// asked for when `jit` is set, as a command that matches text asks for it.
fn jit_flags(plugin: &str, jit: bool) -> Vec<(String, bool)> {
    matchers(plugin, jit)
        .into_iter()
        .map(|m| (m.id, m.jit))
        .collect()
}

/// One lexical rule: its id, whether it has JIT code, and whether the JIT was skipped
/// because the pattern has a variable-length lookbehind.
struct Flags {
    id: String,
    jit: bool,
    skipped: bool,
}

fn matchers(plugin: &str, jit: bool) -> Vec<Flags> {
    let set = RuleSet::from_sources(
        &PluginId::new(plugin).expect("pack id"),
        core_sources(),
        // The core files are trusted under any plugin id here: this test is about the JIT, and
        // `unbounded_scan.rs` covers the refusal a plugin plugin gets.
        &CompileOptions {
            jit,
            trusted_patterns: true,
            ..CompileOptions::default()
        },
    )
    .unwrap_or_else(|e| panic!("the core files load as {plugin}: {e}"));
    let flags: Vec<Flags> = set
        .categories()
        .iter()
        .flat_map(slopvac_rules::LoadedCategory::rules)
        .filter_map(|r| {
            r.matcher().map(|m| Flags {
                id: r.id().to_string(),
                jit: m.is_jit(),
                skipped: m.jit_skipped_for_lookbehind(),
            })
        })
        .collect();
    assert!(!flags.is_empty(), "the core files have lexical rules");
    flags
}

/// Whether this target has a JIT: a trivial pattern compiled for it gets JIT code.
fn target_has_jit() -> bool {
    Pattern::with_jit("a", false, true)
        .expect("a trivial pattern compiles")
        .is_jit()
}

/// Every core pattern runs on the JIT where the target has one, except those with a
/// variable-length lookbehind. PCRE2's JIT cuts the subject short inside such a lookbehind
/// and disagrees with the interpreter (slopvac-8l4.3.99), so `slopvac-pcre2` keeps them on
/// the interpreter. PCRE2's own probe decides the set, so the test derives it. A skipped
/// pattern must also have no JIT code.
#[test]
fn every_core_pattern_runs_on_the_jit_where_the_target_has_one() {
    let has_jit = target_has_jit();
    let flags = matchers("core", true);
    let wrong: Vec<&str> = flags
        .iter()
        .filter(|m| m.jit != (has_jit && !m.skipped))
        .map(|m| m.id.as_str())
        .collect();
    assert!(
        wrong.is_empty(),
        "core rules with the wrong JIT flag (target JIT: {has_jit}): {wrong:?}"
    );
    let skipped: Vec<&str> = flags
        .iter()
        .filter(|m| m.skipped)
        .map(|m| m.id.as_str())
        .collect();
    assert!(
        !skipped.is_empty() && skipped.len() < flags.len(),
        "some, not all, core rules have a variable-length lookbehind: {skipped:?}"
    );
}

/// The core patterns that stay on the interpreter because of a variable-length lookbehind,
/// each with the reason the interpreter is still cheap for it. A new pattern with such a
/// lookbehind fails the test below unless an entry here says how its attempts stay cheap, for
/// example a leading literal guard such as `(?=(?:will|shall)\s)`.
const INTERPRETED: &[(&str, &str)] = &[
    (
        "core:prose-craft.future-tense",
        "its will/shall branch starts with a `(?=(?:will|shall)\\s)` guard, so the interpreter rejects every other word boundary at once",
    ),
    (
        "core:ai-tells-structure.contrastive-appositive",
        "starts with a lookahead on the determiner list that its consuming part repeats, so most positions fail at the first check",
    ),
    (
        "core:prose-inflation.vague-quantifier",
        "its conditional-clause lookbehind follows a guard on the counting words and phrases (`several`, `a number`, `plenty of`, ...), so only those starts run the lookbehind; `vague_quantifier_guard_admits_only_the_counting_phrases` pins it",
    ),
    (
        "core:ste-procedural.condition-after-command",
        "anchored at `^`, so the interpreter tries only line starts; its alternatives have no shared leading literal to guard on",
    ),
];

/// A core pattern that skips the JIT must be named in [`INTERPRETED`], because the interpreter
/// tries an unguarded pattern at every word boundary (slopvac-8l4.23.161). Adding a
/// variable-length lookbehind to a core pattern is a deliberate choice that needs an entry.
#[test]
fn a_core_pattern_that_skips_the_jit_is_named_with_a_reason() {
    let skipped: Vec<String> = matchers("core", true)
        .into_iter()
        .filter(|m| m.skipped)
        .map(|m| m.id)
        .collect();
    let unlisted: Vec<&String> = skipped
        .iter()
        .filter(|id| !INTERPRETED.iter().any(|(listed, _)| listed == id))
        .collect();
    assert!(
        unlisted.is_empty(),
        "core patterns skip the JIT without an INTERPRETED entry: {unlisted:?}"
    );
    let stale: Vec<&str> = INTERPRETED
        .iter()
        .map(|(id, _)| *id)
        .filter(|id| !skipped.iter().any(|s| s == id))
        .collect();
    assert!(
        stale.is_empty(),
        "INTERPRETED names patterns that no longer skip: {stale:?}"
    );
    assert!(INTERPRETED.iter().all(|(_, why)| !why.is_empty()));
}

/// Without a JIT request nothing is skipped, so a skip is only ever a refused JIT.
#[test]
fn no_pattern_is_skipped_when_no_jit_was_asked_for() {
    for (plugin, jit) in [("core", false), ("acme", false)] {
        let skipped: Vec<String> = matchers(plugin, jit)
            .into_iter()
            .filter(|m| m.skipped)
            .map(|m| m.id)
            .collect();
        assert!(
            skipped.is_empty(),
            "{plugin} (jit {jit}) skipped: {skipped:?}"
        );
    }
}

/// A plugin plugin's patterns take the JIT like the core's, with the same skips.
#[test]
fn the_same_patterns_in_a_plugin_plugin_run_on_the_jit_where_the_target_has_one() {
    let has_jit = target_has_jit();
    let wrong: Vec<String> = matchers("acme", true)
        .into_iter()
        .filter(|m| m.jit != (has_jit && !m.skipped))
        .map(|m| m.id)
        .collect();
    assert!(
        wrong.is_empty(),
        "plugin rules with the wrong JIT flag (target JIT: {has_jit}): {wrong:?}"
    );
}

/// A plugin category with one pattern rule that backtracks catastrophically on 64 `a`s and a
/// `b`, and no examples to check at load.
fn catastrophic_category() -> (PathBuf, String) {
    let rule = serde_json::json!({
        "id": "nested",
        "name": "N",
        "message": "m",
        "match": {"kind": "pattern", "pattern": "(a+)+$"},
        "citation": {"source": "s"},
    });
    let category = serde_json::json!({
        "schema_version": 3,
        "id": "c",
        "title": "T",
        "description": "D",
        "rules": [rule],
    });
    (PathBuf::from("c.json"), category.to_string())
}

/// A plugin pattern that makes the JIT give up is redone on the interpreter, so the caller gets
/// the interpreter's typed limit error and not a JIT outcome.
#[test]
fn a_plugin_pattern_that_the_jit_gives_up_on_reports_the_interpreter_match_limit() {
    let set = RuleSet::from_sources(
        &PluginId::new("acme").expect("pack id"),
        [catastrophic_category()],
        &CompileOptions {
            jit: true,
            ..CompileOptions::default()
        },
    )
    .unwrap_or_else(|e| panic!("the category loads: {e}"));
    let rule = set.categories()[0].rules()[0]
        .matcher()
        .expect("a pattern rule");
    assert_eq!(rule.is_jit(), target_has_jit());

    let err = rule
        .is_match(&format!("{}b", "a".repeat(64)))
        .expect_err("a limit error");

    assert!(err.to_string().contains("match limit"), "{err}");
}

/// A plugin category with one pattern rule that sets its own depth limit, and no examples.
fn depth_limited_category() -> (PathBuf, String) {
    let (path, text) = catastrophic_category();
    let text = text.replace("(a+)+$", "(*LIMIT_DEPTH=10)(a|b)*c");
    (path, text)
}

/// A plugin pattern that declares a depth limit stays on the interpreter with the JIT on, so it
/// reports that limit as an incomplete scan. PCRE2's JIT ignores the limit and would match.
#[test]
fn a_plugin_pattern_with_a_declared_depth_limit_runs_on_the_interpreter() {
    let set = RuleSet::from_sources(
        &PluginId::new("acme").expect("pack id"),
        [depth_limited_category()],
        &CompileOptions {
            jit: true,
            ..CompileOptions::default()
        },
    )
    .unwrap_or_else(|e| panic!("the category loads: {e}"));
    let rule = set.categories()[0].rules()[0]
        .matcher()
        .expect("a pattern rule");
    assert!(!rule.is_jit());

    let err = rule
        .is_match(&format!("{}c", "ab".repeat(5_000)))
        .expect_err("a limit error");

    assert!(err.to_string().contains("depth limit"), "{err}");
}

/// Admits JIT code up to `room` bytes and counts what it admitted.
struct JitCap {
    room: usize,
    admitted: usize,
}

impl CompileBudget for JitCap {
    fn reserve(&mut self, _: usize) -> Result<(), BudgetHit> {
        Ok(())
    }

    fn settle(&mut self, _: usize, _: usize) -> Result<(), BudgetHit> {
        Ok(())
    }

    fn admit_jit(&mut self, jit_bytes: usize) -> bool {
        if jit_bytes > self.room - self.admitted {
            return false;
        }
        self.admitted += jit_bytes;
        true
    }
}

/// A plugin category with one pattern rule under a declared match limit of 50 and one `bad`
/// example. The JIT matches the example within the limit; the interpreter counts more match
/// work and stops at it.
fn match_limited_category() -> (PathBuf, String) {
    let rule = serde_json::json!({
        "id": "nested",
        "name": "N",
        "message": "m",
        "match": {"kind": "pattern", "pattern": "(*LIMIT_MATCH=50)(a|aa)+b"},
        "citation": {"source": "s"},
        "examples": [{"bad": format!("{}b", "a".repeat(30))}],
    });
    let category = serde_json::json!({
        "schema_version": 3,
        "id": "c",
        "title": "T",
        "description": "D",
        "rules": [rule],
    });
    (PathBuf::from("c.json"), category.to_string())
}

/// `RuleSet::fit_jit` checks the examples again on each matcher it compiles again for the
/// interpreter. A rule whose example fails there refuses the set with the errors that a load
/// under the tighter budget reports (slopvac-8l4.14.95).
#[test]
fn fit_jit_checks_the_examples_of_each_pattern_it_moves_to_the_interpreter() {
    // Without a JIT the example runs on the interpreter at load, so no JIT load passes it.
    if !target_has_jit() {
        return;
    }
    let plugin = PluginId::new("acme").expect("pack id");
    let options = CompileOptions {
        jit: true,
        ..CompileOptions::default()
    };
    let cap = |room| JitCap { room, admitted: 0 };
    let mut set = RuleSet::from_sources_budgeted(
        &plugin,
        [match_limited_category()],
        &options,
        &mut cap(usize::MAX),
    )
    .unwrap_or_else(|e| panic!("the example passes on the JIT: {e}"));
    assert!(set.rules().next().unwrap().matcher().unwrap().is_jit());
    let direct =
        RuleSet::from_sources_budgeted(&plugin, [match_limited_category()], &options, &mut cap(0))
            .expect_err("the example fails on the interpreter");

    let fitted = set
        .fit_jit(&mut cap(0))
        .expect_err("the example fails on the rebuilt matcher");

    assert_eq!(fitted, direct);
    assert!(
        matches!(fitted.errors(), [e] if matches!(e.kind, LoadErrorKind::Match(_))),
        "{fitted:?}"
    );
    // The failed rebuild is not installed, so a retry under the same budget fails again.
    assert!(set.rules().next().unwrap().matcher().unwrap().is_jit());
    let retried = set
        .fit_jit(&mut cap(0))
        .expect_err("a retry fails the same way");
    assert_eq!(retried, direct);
}

/// A pattern whose JIT code does not fit the budget compiles for the interpreter, and the load
/// goes on: the JIT budget keeps a pattern off the JIT and never refuses a plugin.
#[rstest::rstest]
#[case::no_room(0)]
#[case::room_for_some(64 * 1024)]
fn patterns_past_the_jit_budget_compile_for_the_interpreter(#[case] room: usize) {
    let mut cap = JitCap { room, admitted: 0 };
    let set = RuleSet::from_sources_budgeted(
        &PluginId::new("acme").expect("pack id"),
        core_sources(),
        &CompileOptions {
            jit: true,
            trusted_patterns: true,
            ..CompileOptions::default()
        },
        &mut cap,
    )
    .unwrap_or_else(|e| panic!("the pack loads under any JIT budget: {e}"));
    let matchers: Vec<_> = set
        .categories()
        .iter()
        .flat_map(slopvac_rules::LoadedCategory::rules)
        .filter_map(|r| r.matcher())
        .collect();
    let jit_bytes: usize = matchers.iter().map(|m| m.jit_size()).sum();
    let on_jit = matchers.iter().filter(|m| m.is_jit()).count();

    assert_eq!(jit_bytes, cap.admitted);
    assert!(
        jit_bytes <= room,
        "{jit_bytes} bytes of JIT code over {room}"
    );
    assert!(on_jit < matchers.len(), "every pattern took the JIT");
    if room == 0 {
        assert_eq!(on_jit, 0);
    } else if target_has_jit() {
        assert!(on_jit > 0, "no pattern took the JIT");
    }
}

/// A command that lists or describes rules (`rules`, `explain`, `inspect`) builds them with the
/// default options, so no pattern carries JIT code and the command keeps its memory budget.
#[test]
fn core_patterns_built_for_a_listing_command_have_no_jit_code() {
    let jitted: Vec<String> = jit_flags("core", false)
        .into_iter()
        .filter(|(_, jit)| *jit)
        .map(|(id, _)| id)
        .collect();
    assert!(jitted.is_empty(), "listing rules on the JIT: {jitted:?}");
}

/// The two interpreted patterns with a leading guard, each with its `ignore_case` flag and
/// the guard text. The interpreter only reaches the pattern body where the guard holds.
const GUARDED: &[(&str, bool, &str)] = &[
    (
        "core:prose-craft.future-tense",
        false,
        "(?=(?:will|shall)\\s)",
    ),
    (
        "core:ai-tells-structure.contrastive-appositive",
        true,
        "(?=(?:the|a|an|this|that|these|those|our|your|my|his|her|its|their)\\s)",
    ),
];

/// The guards of [`GUARDED`] keep the interpreter cheap (slopvac-8l4.23.161). PCRE2 reports
/// no start property for them (an alternation or a lookbehind follows), so this counts work
/// instead of time. The interpreter match limit caps the internal `match()` calls of one match
/// attempt, and PCRE2 resets the count at each start position, so this bounds the work per
/// attempt, not the total over the scan. On 3.9 KB of prose with no `will`, `shall` or
/// determiner, one attempt of the guarded patterns needs at most 33 and 16 calls, and the same
/// patterns without the guard need 867 and 224, so a limit of 100 holds with the guards and
/// fails without either. The subject has no match, so the spans do not matter. Each rule is
/// its own case, so removing both guards reports both failures.
#[rstest::rstest]
#[case::future_tense("core:prose-craft.future-tense")]
#[case::contrastive_appositive("core:ai-tells-structure.contrastive-appositive")]
fn the_guards_keep_the_interpreter_within_a_small_match_budget(#[case] id: &str) {
    const BUDGET: u32 = 100;
    let (_, caseless, _guard) = GUARDED
        .iter()
        .find(|(guarded, _, _)| *guarded == id)
        .unwrap_or_else(|| panic!("{id} is in GUARDED"));
    let subject = "Rust compiles code quickly. Tests run often, builds finish soon. ".repeat(60);
    let source = core_pattern(id);
    let pattern = Pattern::with_match_limit(&source, *caseless, BUDGET)
        .unwrap_or_else(|e| panic!("{id} compiles: {e}"));
    let spans = pattern
        .find_all(&subject)
        .unwrap_or_else(|e| panic!("{id} needs more than {BUDGET} match calls: {e}"));
    assert!(spans.is_empty(), "{id} matches the probe text: {spans:?}");
}

/// The pattern source of the lexical core rule `id` (`core:<category>.<rule>`), as the core
/// load builds it from the rule's own category file.
fn core_pattern(id: &str) -> String {
    let category = id
        .strip_prefix("core:")
        .and_then(|rest| rest.split_once('.'))
        .map_or_else(|| panic!("{id} is a core rule id"), |(c, _)| c);
    let file = format!("{category}.json");
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../slopvac-plugin-loader/core/categories")
        .join(&file);
    let text = std::fs::read_to_string(&path).expect("read the category file");
    let sources = [(PathBuf::from(file), text)];
    let set = RuleSet::from_sources(
        &PluginId::new("core").expect("pack id"),
        sources,
        &CompileOptions {
            trusted_patterns: true,
            ..CompileOptions::default()
        },
    )
    .expect("the core files load");
    set.categories()
        .iter()
        .flat_map(slopvac_rules::LoadedCategory::rules)
        .find(|r| r.id().to_string() == id)
        .and_then(|r| r.matcher())
        .map_or_else(
            || panic!("{id} is a lexical core rule"),
            |m| m.source().to_owned(),
        )
}

/// `negative-inventory-core` looks for a requirement in a bounded window after each match
/// (slopvac-8l4.23.229). Its lookahead used to read to the end of the sentence at every
/// match, so a line of many matches and no sentence end cost time quadratic in its length:
/// one match attempt needed about 360 interpreter match calls per repetition of the probe
/// that follows it (17,901 at 50 repetitions, 72,351 at 200). With the window, one attempt
/// needs 3,858 calls at any length, so a limit of 10,000 holds on 100 repetitions and fails on
/// the unbounded lookahead from about 30 on. The match limit counts the calls of one attempt, so this bounds
/// the work per match without a clock. The count shows that every match is still found.
#[test]
fn negative_inventory_does_bounded_work_per_match_on_one_long_line() {
    const BUDGET: u32 = 10_000;
    const REPEATS: usize = 100;
    let id = "core:ai-tells-structure.negative-inventory-core";
    let pattern = Pattern::with_match_limit(&core_pattern(id), true, BUDGET)
        .unwrap_or_else(|e| panic!("{id} compiles: {e}"));
    let spans = pattern
        .find_all(&"it does not pin it ".repeat(REPEATS))
        .unwrap_or_else(|e| panic!("{id} needs more than {BUDGET} match calls: {e}"));
    assert_eq!(spans.len(), REPEATS);
}

/// The lead guard of `vague-quantifier`: the pattern up to its conditional-clause lookbehind.
fn vague_quantifier_guard() -> String {
    let (_, text) = core_sources()
        .into_iter()
        .find(|(p, _)| p.as_os_str() == "prose-inflation.json")
        .expect("prose-inflation.json");
    let json: serde_json::Value = serde_json::from_str(&text).expect("valid JSON");
    let rules = json["rules"].as_array().expect("a rules array");
    let rule = rules
        .iter()
        .find(|r| r["id"] == "vague-quantifier")
        .expect("vague-quantifier");
    let pattern = rule["match"]["pattern"].as_str().expect("a pattern");
    let end = pattern
        .find("(?<!")
        .expect("the conditional-clause lookbehind");
    pattern[..end].to_owned()
}

/// The interpreter runs the 120-character conditional-clause lookbehind of `vague-quantifier`
/// only where its lead guard passes. The guard admits the counting words and phrases and no
/// ordinary article, so prose full of `a` costs one failed guard check per word boundary.
#[test]
fn vague_quantifier_guard_admits_only_the_counting_phrases() {
    let guard = Pattern::new(&format!("{}\\w+", vague_quantifier_guard()), true)
        .expect("the guard compiles");
    let ordinary = "A file in a test of a run reads a line and a word, as a rule.";
    let admitted = guard.find_all(ordinary).expect("the guard runs");
    assert!(
        admitted.is_empty(),
        "ordinary articles pass the guard: {admitted:?}"
    );
    for phrase in [
        "several",
        "various",
        "numerous",
        "myriad",
        "countless",
        "innumerable",
        "plenty of",
        "lots of",
        "a lot of",
        "a number of",
        "a variety of",
        "a handful of",
        "a large number of",
        "a small amount of",
        "a good number of",
        "a fair amount of",
    ] {
        let text = format!("It ran {phrase} checks.");
        assert_eq!(
            guard.find_all(&text).expect("the guard runs").len(),
            1,
            "the guard misses `{phrase}`"
        );
    }
}

/// `negative-inventory-core` sets a match aside when a requirement follows it in the same
/// sentence, starting within the next 200 characters (slopvac-8l4.23.229). Every suffix
/// branch reads a bounded length: at most three whitespace characters between its words and
/// at most three introducers before `do not` or `never`, so no branch reads further than about
/// 240 characters past the match. The window counts characters, not bytes, so a gap of
/// two-byte characters has the same cutoff as a gap of ASCII.
///
/// The gap to the requirement is the space after `pin`, `count` fillers and any space that
/// opens the suffix: a gap of 200 sets the match aside and one of 201 does not, for each
/// branch.
#[rstest::rstest]
#[case::keyword_inside("a", 198, " must hold.", false)]
#[case::keyword_past("a", 199, " must hold.", true)]
#[case::keyword_multibyte_inside("é", 198, " must hold.", false)]
#[case::keyword_multibyte_past("é", 199, " must hold.", true)]
#[case::required_inside("a", 198, " is required.", false)]
#[case::required_past("a", 199, " is required.", true)]
#[case::required_three_spaces("a", 1, " is   required.", false)]
#[case::required_four_spaces("a", 1, " is    required.", true)]
#[case::mark_inside("a", 199, "; do not run it.", false)]
#[case::mark_past("a", 200, "; do not run it.", true)]
#[case::do_not_three_spaces("a", 1, "; do   not run it.", false)]
#[case::do_not_four_spaces("a", 1, "; do    not run it.", true)]
#[case::three_introducers("a", 1, "; then then then never run it.", false)]
#[case::four_introducers("a", 1, "; then then then then never run it.", true)]
#[case::three_spaces_after_the_mark("a", 1, ";   never run it.", false)]
#[case::four_spaces_after_the_mark("a", 1, ";    never run it.", true)]
fn negative_inventory_reads_a_requirement_within_200_characters(
    #[case] filler: &str,
    #[case] count: usize,
    #[case] suffix: &str,
    #[case] flagged: bool,
) {
    let id = "core:ai-tells-structure.negative-inventory-core";
    let pattern = Pattern::with_match_limit(&core_pattern(id), true, 10_000_000)
        .unwrap_or_else(|e| panic!("{id} compiles: {e}"));
    let text = format!("The key does not pin {}{suffix}", filler.repeat(count));
    let spans = pattern
        .find_all(&text)
        .expect("the match stays within the limit");
    assert_eq!(!spans.is_empty(), flagged, "{spans:?}");
}

/// A run of introducers after the mark is a bounded part of the suffix, so a long run of them
/// does not set the match aside however close the mark is (slopvac-8l4.23.229).
#[test]
fn negative_inventory_reads_no_requirement_past_a_long_run_of_introducers() {
    let id = "core:ai-tells-structure.negative-inventory-core";
    let pattern = Pattern::with_match_limit(&core_pattern(id), true, 10_000_000)
        .unwrap_or_else(|e| panic!("{id} compiles: {e}"));
    let text = format!(
        "The key does not pin it; {}never run this.",
        "then ".repeat(50)
    );
    let spans = pattern
        .find_all(&text)
        .expect("the match stays within the limit");
    assert_eq!(spans.len(), 1, "{spans:?}");
    assert_eq!(spans[0], 8..20, "the match is `does not pin`");
}
