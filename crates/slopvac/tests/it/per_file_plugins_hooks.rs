//! Slice-3 boundary of per-file plugins (config.md, section 1.3.5): a run whose root config
//! names a code route takes every plugin, hook and format from the root config, as before
//! per-file plugins, even for an input below a child config that lists its own data plugin.
//!
//! PR-justified: the case runs a code plugin through the installed binary, which is the
//! contract; slice 4 flips it in the commit that moves hooks per file.
#![cfg(unix)]
#![allow(
    clippy::format_push_string,
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::hooks_s2_support;

use hooks_s2_support::{World, config, scorer};
use serde_json::json;

/// The root config lists the code plugin `acme` with a scorer route; `c/` does not extend it
/// and lists the data plugin `beta`. `lint c/x.md` scores `c/x.md` with `acme`'s scorer, and
/// applies no rule of `beta`. A compatibility assertion: slice 4 flips it to
/// `a_root_hook_stops_below_a_non_extending_child`.
#[test]
fn slice3_a_root_hook_below_a_non_extending_child_runs_as_before() {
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

    let run = world.lint(&["c/x.md"]);

    assert_eq!(run.code, Some(0), "{}\n{}", run.report, run.stderr);
    assert_eq!(
        run.doc("c/x.md")["plugin_scores"],
        json!([{"hook": "acme:quality", "score": 42.5, "status": "scored"}]),
        "{}",
        run.report
    );
    let rules: Vec<&str> = run.doc("c/x.md")["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["rule_id"].as_str())
        .collect();
    assert!(!rules.iter().any(|r| r.starts_with("beta:")), "{rules:?}");
    assert_eq!(world.requests("scorer/score").len(), 1);
}
