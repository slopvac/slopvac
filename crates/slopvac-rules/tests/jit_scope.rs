//! Which rule patterns run on the PCRE2 JIT (docs/contract/rules.md, "PCRE2 patterns"). The
//! patterns of the built-in core pack do, where the target has a JIT. Plugin patterns are
//! untrusted (threat-model.md, X1), so they run on the interpreter under its match limit.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::path::PathBuf;

use slopvac_model::PackId;
use slopvac_rules::{CompileOptions, RuleSet};
use slopvac_text::Pattern;

fn core_sources() -> Vec<(PathBuf, String)> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/core-v3");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("read core-v3")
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

/// The JIT flag of every lexical matcher of the core files loaded as `pack`, with the JIT
/// asked for when `jit` is set, as a command that matches text asks for it.
fn jit_flags(pack: &str, jit: bool) -> Vec<(String, bool)> {
    let set = RuleSet::from_sources(
        &PackId::new(pack).expect("pack id"),
        core_sources(),
        &CompileOptions {
            jit,
            ..CompileOptions::default()
        },
    )
    .unwrap_or_else(|e| panic!("the core files load as {pack}: {e}"));
    let flags: Vec<(String, bool)> = set
        .categories()
        .iter()
        .flat_map(slopvac_rules::LoadedCategory::rules)
        .filter_map(|r| r.matcher().map(|m| (r.id().to_string(), m.is_jit())))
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

#[test]
fn every_core_pattern_runs_on_the_jit_where_the_target_has_one() {
    let expected = target_has_jit();
    let wrong: Vec<String> = jit_flags("core", true)
        .into_iter()
        .filter(|(_, jit)| *jit != expected)
        .map(|(id, _)| id)
        .collect();
    assert!(
        wrong.is_empty(),
        "core rules with jit != {expected}: {wrong:?}"
    );
}

#[test]
fn the_same_patterns_in_a_plugin_pack_run_on_the_interpreter() {
    let jitted: Vec<String> = jit_flags("acme", true)
        .into_iter()
        .filter(|(_, jit)| *jit)
        .map(|(id, _)| id)
        .collect();
    assert!(jitted.is_empty(), "plugin rules on the JIT: {jitted:?}");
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
