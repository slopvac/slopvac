//! Hook wiring S6: `slopvac setup --list` with plugin recipes (design r3, section 6.1).
//!
//! The tests assert on the JSON of `--format json`, never on the text report.
#![cfg(unix)]

mod hooks_s6;

use hooks_s6::{Plugin, World, config, write};

/// Two plugins with the same recipe shape; `beta` is untrusted. Both are listed.
fn two_plugins() -> World {
    World::new(
        &[
            Plugin::new("acme").recipe("kit", &["zed"]),
            Plugin::new("beta").recipe("kit", &["zed"]).untrusted(),
        ],
        &config(&["acme", "beta"], &["acme:kit", "beta:kit"], ""),
    )
}

/// "`--list` ... spawns nothing."
#[test]
fn list_starts_no_plugin() {
    let w = two_plugins();
    w.setup(&["--list"]).assert_ok();
    assert_eq!(w.all_spawns(), 0);
}

/// "`--list` ... spawns nothing." (boundary: `--list` next to a harness, `--apply`, `--check`,
/// `--remove` or `--diff` is a usage error before anything is dispatched, so a run that asks
/// to list cannot start a plugin or write a file)
#[test]
fn list_with_a_harness_or_a_write_flag_is_a_usage_error_that_spawns_and_writes_nothing() {
    let w = two_plugins();
    w.plan("acme", "kit", &[write("zed.md", "zed\n")]);
    let before = w.tree();
    for args in [
        &["acme:zed", "--list"][..],
        &["acme:zed", "--list", "--apply"],
        &["--list", "--apply"],
        &["--list", "--check"],
        &["--list", "--remove"],
        &["--list", "--diff"],
    ] {
        let run = w.setup(args);
        assert_eq!(run.code, Some(2), "{args:?}: {}", run.stderr);
        assert!(run.stdout.is_empty(), "{args:?}: {}", run.stdout);
        assert_eq!(w.all_spawns(), 0, "{args:?}");
        assert_eq!(w.tree(), before, "{args:?} wrote");
    }
}

/// "`--list` prints built-ins" (independent oracle: the exact names, in listing order)
#[test]
fn list_names_the_built_in_harnesses_exactly() {
    let w = World::new(&[], &config(&[], &[], ""));
    let run = w.setup(&["--list", "--format", "json"]);
    run.assert_ok();
    let doc = run.json();
    let names: Vec<&str> = doc["harnesses"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        ["agents", "codex", "pi", "omp", "kiro", "claude", "opencode"]
    );
}

/// "`--list` prints built-ins, then each listed recipe from its manifest with its route
/// status."
#[test]
fn list_prints_the_built_ins_then_each_listed_recipe() {
    let w = two_plugins();
    let run = w.setup(&["--list", "--format", "json"]);
    run.assert_ok();
    let doc = run.json();
    assert_eq!(doc["mode"], "list");
    let rows = doc["harnesses"].as_array().unwrap();
    let sources: Vec<&str> = rows.iter().map(|r| r["source"].as_str().unwrap()).collect();
    let builtins = slopvac_agents::harness::names().len();
    assert!(
        sources[..builtins].iter().all(|s| *s == "built-in"),
        "{doc}"
    );
    assert!(sources[builtins..].iter().all(|s| *s == "recipe"), "{doc}");
    let names: Vec<&str> = rows[..builtins]
        .iter()
        .map(|r| r["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, slopvac_agents::harness::names());
    // The harness name is what a user types; the hook id is the plugin's own name for it.
    let recipes: Vec<(&str, &str, &str)> = rows[builtins..]
        .iter()
        .map(|r| {
            (
                r["plugin"].as_str().unwrap(),
                r["hook"].as_str().unwrap(),
                r["name"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(recipes, [("acme", "kit", "zed"), ("beta", "kit", "zed")]);
}

/// "... from its manifest with its route status." (an untrusted recipe is listed from its
/// manifest, and its status differs from a trusted one)
#[test]
fn list_shows_an_untrusted_recipe_with_another_status_than_a_trusted_one() {
    let w = two_plugins();
    let run = w.setup(&["--list", "--format", "json"]);
    run.assert_ok();
    let doc = run.json();
    let status = |plugin: &str| -> String {
        doc["harnesses"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["plugin"] == plugin)
            .map(|r| r["status"].as_str().unwrap().to_owned())
            .unwrap()
    };
    assert_eq!(status("acme"), "ready");
    assert_eq!(status("beta"), "untrusted");
    assert_eq!(w.spawns("beta"), 0);
}

/// "`--list` prints built-ins, then each listed recipe" (absence: a recipe that `recipes` does
/// not list is not printed).
#[test]
fn list_omits_a_recipe_that_recipes_does_not_list() {
    let w = World::new(
        &[
            Plugin::new("acme").recipe("kit", &["zed"]),
            Plugin::new("beta").recipe("vim", &["vim"]),
        ],
        &config(&["acme", "beta"], &["acme:kit"], ""),
    );
    let run = w.setup(&["--list", "--format", "json"]);
    run.assert_ok();
    let doc = run.json();
    let plugins: Vec<&str> = doc["harnesses"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["plugin"].as_str())
        .collect();
    assert_eq!(plugins, ["acme"]);
    assert_eq!(w.all_spawns(), 0);
}
