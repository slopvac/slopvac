//! Per-file hooks (config.md, section 1.3.5): each input takes `[[plugins]]`, `[hooks]` and
//! `[formats]` from its own effective config, and a file of a mapped suffix is selected only under
//! a config that maps it.
//!
//! PR-justified: each case runs a code plugin through the installed binary, which is the
//! contract; a PR that changes hook routing must catch a regression before merge.
#![cfg(unix)]
#![allow(
    clippy::format_push_string,
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::hooks_s2_support;

use hooks_s2_support::{World, config, extractor, scorer};
use serde_json::json;

/// The root config lists the code plugin `acme` with a scorer route; `c/` does not extend it
/// and lists the data plugin `beta`. `lint c/x.md`
/// applies the rules of `beta` and calls no hook of `acme`: the root config's hooks stop below
/// a child config that does not extend it.
#[test]
fn a_root_hook_stops_below_a_non_extending_child() {
    let world = World::new(
        &[scorer("quality")],
        &config("", "[[hooks.scorers]]\nhook = \"acme:quality\"\n"),
    );
    world.trust();
    world.script(&json!({"hooks": {"quality": {"default": {"score": 42.5}}}}));
    world.write(
        "c/plugins/beta/slopvac-plugin.toml",
        "schema_version = 3\nid = \"beta\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
         kind = \"data\"\n\n[provides]\ncategories = [\"categories/c.json\"]\n",
    );
    world.write(
        "c/plugins/beta/categories/c.json",
        r#"{"schema_version":3,"id":"c","title":"T","description":"D","rules":[{"id":"r0","name":"N","message":"m","match":{"kind":"pattern","pattern":"betaword"},"citation":{"source":"s"}}]}"#,
    );
    let digest = slopvac_plugins::extract::tree_hash_as(
        &world.project().join("c/plugins/beta"),
        slopvac_plugins::extract::ExecSource::Modes,
    )
    .unwrap();
    world.write(
        "c/slopvac.toml",
        "schema_version = 3\n\n[[plugins]]\nid = \"beta\"\nsource = \"plugins/beta\"\n",
    );
    world.write(
        "c/.slopvac/plugins.lock",
        format!(
            "schema_version = 3\n\n[[plugins]]\nid = \"beta\"\nkind = \"data\"\n\
             version = \"1.0.0\"\nslopvac_api = 1\nsource = \"plugins/beta\"\n\
             digest = \"{digest}\"\n"
        ),
    );
    world.write("c/x.md", "# Title\n\nPlain betaword words.\n");
    world.step_in("c", &["--offline", "plugins", "trust", "beta"]);

    let run = world.lint(&["c/x.md"]);

    assert_eq!(run.code, Some(0), "{}\n{}", run.report, run.stderr);
    let rules: Vec<&str> = run.doc("c/x.md")["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["rule_id"].as_str())
        .collect();
    assert!(rules.contains(&"beta:c.r0"), "{rules:?}");
    assert_eq!(world.requests("scorer/score").len(), 0);
    assert_eq!(world.spawns(), 0);
}

/// The root config lists `acme` with no hook; `c/` does not extend it and routes `acme`'s scorer
/// from its own copy and lock. `c/x.md` is scored and `x.md` is not.
#[test]
fn a_child_config_scores_its_own_files_with_its_own_hook() {
    let world = World::new(&[scorer("quality")], &config("", ""));
    world.trust();
    world.child("c", "[[hooks.scorers]]\nhook = \"acme:quality\"\n");
    world.script(&json!({"hooks": {"quality": {"default": {"score": 42.5}}}}));
    world.write("c/x.md", "# Title\n\nPlain words.\n");
    world.write("x.md", "# Title\n\nPlain words.\n");

    let run = world.lint(&["x.md", "c/x.md"]);

    assert_eq!(run.code, Some(0), "{}\n{}", run.report, run.stderr);
    assert_eq!(
        run.doc("c/x.md")["plugin_scores"],
        json!([{"hook": "acme:quality", "score": 42.5, "status": "scored"}]),
        "{}",
        run.report
    );
    assert_ne!(
        run.doc("x.md")["plugin_scores"],
        run.doc("c/x.md")["plugin_scores"]
    );
    assert_eq!(world.requests("scorer/score").len(), 1);
}

/// `c/` maps `.adoc` to `acme`'s extractor and the root config maps nothing. `lint .` reads
/// `c/a.adoc` through the hook and selects no `b.adoc` at the root.
#[test]
fn a_child_mapped_suffix_selects_only_the_files_of_its_config() {
    let world = World::new(&[extractor("asciidoc", &[".adoc"])], &config("", ""));
    world.trust();
    world.child("c", "[hooks.extractors]\n\".adoc\" = \"acme:asciidoc\"\n");
    world.script(&json!({"hooks": {"asciidoc": {"default": {"segments": [
        {"span": {"start": 0, "end": 4}, "context": "prose"}
    ]}}}}));
    world.write("c/a.adoc", "text\n");
    world.write("b.adoc", "text\n");

    let run = world.lint(&["."]);

    assert_eq!(run.code, Some(0), "{}\n{}", run.report, run.stderr);
    let paths: Vec<&str> = run.report["documents"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["path"].as_str())
        .filter(|p| p.contains("a.adoc"))
        .collect();
    assert_eq!(paths, ["c/a.adoc"], "{}", run.report);
    assert_eq!(world.requests("extractor/extract").len(), 1);
}

/// `n/slopvac.toml` does not parse and `n/` holds only a file of a suffix that no built-in kind
/// reads. `lint .` reports the failure of that config and exits 2.
#[test]
fn a_broken_nested_config_over_custom_suffix_files_exits_2() {
    let world = World::new(&[scorer("quality")], &config("", ""));
    world.write("n/slopvac.toml", "schema_version = 3\nbogus = [\n");
    world.write("n/z.adoc", "text\n");

    let run = world.lint(&["."]);

    assert_eq!(run.code, Some(2), "{}\n{}", run.report, run.stderr);
    let codes: Vec<&str> = run.report["notices"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|n| n["code"].as_str())
        .collect();
    assert!(codes.contains(&"config-parse"), "{}", run.report);
}

/// Hooks run config by config, in the order of each config's first input, and in input order
/// within a config (config.md, section 1.3.5). The root config and `c/` each route the scorer;
/// for the operands `x.md c/x.md y.md`, the scorer reads `x.md`, then `y.md`, then `c/x.md`,
/// and each config starts its own plugin process once.
#[test]
fn hooks_run_config_by_config_in_the_order_of_each_configs_first_input() {
    let route = "[[hooks.scorers]]\nhook = \"acme:quality\"\n";
    let world = World::new(&[scorer("quality")], &config("", route));
    world.trust();
    world.child("c", route);
    world.script(&json!({"hooks": {"quality": {"default": {"score": 42.5}}}}));
    world.write("x.md", "# Title\n\nWords one.\n");
    world.write("c/x.md", "# Title\n\nWords two.\n");
    world.write("y.md", "# Title\n\nWords three.\n");

    let run = world.lint(&["x.md", "c/x.md", "y.md"]);

    assert_eq!(run.code, Some(0), "{}\n{}", run.report, run.stderr);
    let order: Vec<String> = world
        .documents("scorer/score")
        .iter()
        .filter_map(|d| d["text"].as_str())
        .filter_map(|t| t.split_whitespace().last().map(str::to_owned))
        .collect();
    assert_eq!(order, ["one.", "three.", "two."]);
    assert_eq!(world.spawns(), 2);
}

/// Offline for document hooks comes from each input's own config (config.md, section 1.3.5).
/// The plugin declares `network = true`. The root config is online and scores `x.md`; `c/` sets
/// `offline = true`, so its scorer does not start and `c/x.md` is incomplete with
/// `offline-network-needed`. A compatibility assertion: the host of each config already read
/// that config's `offline` before this slice; the check now also runs at the preflight.
#[test]
fn an_offline_child_config_starts_no_network_plugin_for_its_files() {
    let world = World::networked(
        &[scorer("quality")],
        &config("", "[[hooks.scorers]]\nhook = \"acme:quality\"\n"),
    );
    world.trust();
    world.child(
        "c",
        "[network]\noffline = true\n\n[[hooks.scorers]]\nhook = \"acme:quality\"\n",
    );
    world.script(&json!({
        "requires_network": true,
        "hooks": {"quality": {"default": {"score": 42.5}}}
    }));
    world.write("c/x.md", "# Title\n\nPlain words.\n");
    world.write("x.md", "# Title\n\nPlain words.\n");

    let run = world.lint(&["x.md", "c/x.md"]);

    assert_eq!(run.code, Some(2), "{}\n{}", run.report, run.stderr);
    assert_eq!(
        run.doc("x.md")["plugin_scores"],
        json!([{"hook": "acme:quality", "score": 42.5, "status": "scored"}]),
        "{}",
        run.stderr
    );
    assert!(
        run.reported("c/x.md", "offline-network-needed"),
        "{}",
        run.report
    );
    assert_eq!(world.requests("scorer/score").len(), 1);
}
