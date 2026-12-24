//! Hook wiring S6: harness names, collisions, the `recipes` allowlist, options and the route
//! checks of `slopvac setup <plugin>:<harness>` (design r3, section 6.1 and "Trust and
//! routing"). Each test quotes the contract sentence it checks.
#![cfg(unix)]

use crate::hooks_s6;

use hooks_s6::{Plugin, World, config, write};
use serde_json::json;

/// `acme` with the recipe hook `kit`, which claims the harness `zed`, and allowed.
fn acme_kit() -> World {
    let w = World::new(
        &[Plugin::new("acme").recipe("kit", &["zed"])],
        &config(&["acme"], &["acme:kit"], ""),
    );
    w.plan("acme", "kit", &[write("zed.md", "zed\n")]);
    w
}

/// "`setup <p>:<harness>` needs the recipe hook in `recipes`." / "`slopvac setup acme:zed`
/// takes the qualified form."
///
/// The hook id (`kit`) differs from the harness (`zed`), so the selector is read as plugin and
/// harness, and the request names both.
#[test]
fn the_qualified_form_runs_the_listed_recipe_that_claims_the_harness() {
    let w = acme_kit();
    w.setup(&["acme:zed", "--apply"]).assert_ok();
    assert_eq!(w.read("zed.md"), "zed\n");
    let req = w.requests("acme");
    assert_eq!(req.len(), 1, "{req:?}");
    assert_eq!(req[0]["recipe"], "kit");
    assert_eq!(req[0]["harness"], "zed");
}

/// "A bare name works when exactly one listed recipe claims it and no built-in harness uses
/// it."
#[test]
fn a_bare_name_runs_the_one_listed_recipe_that_claims_it() {
    let w = acme_kit();
    w.setup(&["zed", "--apply"]).assert_ok();
    assert_eq!(w.read("zed.md"), "zed\n");
    let req = w.requests("acme");
    assert_eq!(req.len(), 1, "{req:?}");
    assert_eq!(
        (&req[0]["recipe"], &req[0]["harness"]),
        (&json!("kit"), &json!("zed"))
    );
}

/// "A bare name works when exactly one listed recipe claims it" (boundary: a second plugin
/// claims the harness too, but `recipes` does not list it, so it does not count).
#[test]
fn a_bare_name_ignores_a_claim_of_an_unlisted_recipe() {
    let w = World::new(
        &[
            Plugin::new("acme").recipe("kit", &["zed"]),
            Plugin::new("beta").recipe("kit", &["zed"]),
        ],
        &config(&["acme", "beta"], &["acme:kit"], ""),
    );
    w.plan("acme", "kit", &[write("zed.md", "acme\n")]);
    w.plan("beta", "kit", &[write("zed.md", "beta\n")]);
    w.setup(&["zed", "--apply"]).assert_ok();
    assert_eq!(w.read("zed.md"), "acme\n");
    assert_eq!(w.spawns("beta"), 0);
}

/// "A bare name works when exactly one listed recipe claims it and no built-in harness uses
/// it." (absence: a bare name that a built-in harness uses runs the built-in, not the plugin)
#[test]
fn a_bare_name_that_a_built_in_harness_uses_never_reaches_the_plugin() {
    let builtin = slopvac_agents::harness::names()[0];
    let w = World::new(
        &[Plugin::new("acme").recipe("kit", &[builtin])],
        &config(&["acme"], &["acme:kit"], ""),
    );
    w.plan("acme", "kit", &[write("from-plugin.md", "x\n")]);
    w.setup(&[builtin]).assert_ok();
    assert_eq!(w.spawns("acme"), 0);
    assert!(!w.exists("from-plugin.md"));
}

/// "A bare name works when exactly one listed recipe claims it" (boundary: `pi` is a built-in
/// alias, and a listed recipe that claims it keeps the name; the plan stays read-only)
#[test]
fn a_listed_recipe_that_claims_pi_keeps_the_bare_name_over_the_built_in_alias() {
    let w = World::new(
        &[Plugin::new("acme").recipe("kit", &["pi"])],
        &config(&["acme"], &["acme:kit"], ""),
    );
    w.plan("acme", "kit", &[write("from-plugin.md", "x\n")]);
    let before = w.tree();
    w.setup(&["pi"]).assert_ok();
    assert_eq!(w.requests("acme").len(), 1, "the recipe was not asked");
    assert_eq!(w.requests("acme")[0]["harness"], "pi");
    assert_eq!(w.tree(), before, "a plan wrote files");
    assert!(!w.exists("AGENTS.md") && !w.exists(".agents/skills"));
}

/// "`slopvac setup acme:zed` takes the qualified form." (boundary: the qualified form reaches
/// a recipe whose harness a built-in also uses)
#[test]
fn the_qualified_form_reaches_a_recipe_for_a_built_in_harness_name() {
    let builtin = slopvac_agents::harness::names()[0];
    let w = World::new(
        &[Plugin::new("acme").recipe("kit", &[builtin])],
        &config(&["acme"], &["acme:kit"], ""),
    );
    w.plan("acme", "kit", &[write("from-plugin.md", "x\n")]);
    w.setup(&[&format!("acme:{builtin}"), "--apply"])
        .assert_ok();
    assert_eq!(w.read("from-plugin.md"), "x\n");
    assert_eq!(w.requests("acme")[0]["harness"], builtin);
}

/// "Two hooks that claim one harness, across plugins or within one plugin, refuse the bare
/// name with `setup-harness-collision`." (across plugins)
#[test]
fn a_bare_name_two_plugins_claim_is_refused_with_setup_harness_collision() {
    let w = World::new(
        &[
            Plugin::new("acme").recipe("kit", &["zed"]),
            Plugin::new("beta").recipe("kit", &["zed"]),
        ],
        &config(&["acme", "beta"], &["acme:kit", "beta:kit"], ""),
    );
    w.plan("acme", "kit", &[write("zed.md", "acme\n")]);
    w.plan("beta", "kit", &[write("zed.md", "beta\n")]);
    let before = w.tree();
    w.setup(&["zed", "--apply"])
        .assert_refused("setup-harness-collision");
    assert_eq!(w.all_spawns(), 0);
    assert_eq!(w.tree(), before);
}

/// "Two hooks that claim one harness, across plugins ..., refuse the bare name" (boundary:
/// the qualified form still picks one of them, and the other plugin never starts).
#[test]
fn the_qualified_form_picks_one_of_two_plugins_that_claim_a_harness() {
    let w = World::new(
        &[
            Plugin::new("acme").recipe("kit", &["zed"]),
            Plugin::new("beta").recipe("kit", &["zed"]),
        ],
        &config(&["acme", "beta"], &["acme:kit", "beta:kit"], ""),
    );
    w.plan("acme", "kit", &[write("zed.md", "acme\n")]);
    w.plan("beta", "kit", &[write("zed.md", "beta\n")]);
    w.setup(&["beta:zed", "--apply"]).assert_ok();
    assert_eq!(w.read("zed.md"), "beta\n");
    assert_eq!(w.spawns("acme"), 0);
}

/// "Two hooks that claim one harness, ... within one plugin, refuse the bare name with
/// `setup-harness-collision`. A claim within one plugin is refused at load."
///
/// The manifest may fail `plugins trust` itself, since the load refuses it; the world then
/// keeps the plugin untrusted. The bare-name collision is read from the claims before trust. Either way no process starts and no file changes.
#[test]
fn two_hooks_of_one_plugin_that_claim_a_harness_are_refused_before_any_spawn() {
    let w = World::new(
        &[Plugin::new("acme")
            .recipe("kit", &["zed"])
            .recipe("kat", &["zed"])
            .trust_if_loadable()],
        &config(&["acme"], &["acme:kit", "acme:kat"], ""),
    );
    w.plan("acme", "kit", &[write("zed.md", "kit\n")]);
    w.plan("acme", "kat", &[write("zed.md", "kat\n")]);
    let before = w.tree();
    w.setup(&["zed", "--apply"])
        .assert_refused("setup-harness-collision");
    let qualified = w.setup(&["acme:zed", "--apply"]);
    assert_eq!(qualified.code, Some(2), "{}", qualified.stderr);
    assert_eq!(w.spawns("acme"), 0);
    assert_eq!(w.tree(), before);
}

/// "... refuse the bare name with `setup-harness-collision`" (scope: a collision for `zed`
/// never blocks the built-in `pi`, and the invalid plugin never runs)
#[test]
fn a_collision_for_another_harness_does_not_block_the_built_in_pi() {
    let w = World::new(
        &[Plugin::new("acme")
            .recipe("kit", &["zed"])
            .recipe("kat", &["zed"])
            .trust_if_loadable()],
        &config(&["acme"], &["acme:kit", "acme:kat"], ""),
    );
    w.setup(&["pi"]).assert_ok();
    assert!(w.exists("AGENTS.md") && w.exists(".agents/skills"));
    assert_eq!(w.spawns("acme"), 0);
}

/// "... refuse the bare name with `setup-harness-collision`" (scope: two claims for `pi`
/// refuse `setup pi` and write nothing)
#[test]
fn two_hooks_of_one_plugin_that_claim_pi_are_refused_without_writing() {
    let w = World::new(
        &[Plugin::new("acme")
            .recipe("kit", &["pi"])
            .recipe("kat", &["pi"])
            .trust_if_loadable()],
        &config(&["acme"], &["acme:kit", "acme:kat"], ""),
    );
    let before = w.tree();
    w.setup(&["pi"]).assert_refused("setup-harness-collision");
    assert_eq!(w.spawns("acme"), 0);
    assert_eq!(w.tree(), before);
}

/// "A bare name works when exactly one listed recipe claims it" (absence: a bare name that no
/// listed recipe claims and no built-in uses runs nothing).
#[test]
fn a_bare_name_that_nothing_claims_is_refused_before_any_spawn() {
    let w = acme_kit();
    let before = w.tree();
    let run = w.setup(&["vim", "--apply"]);
    assert_eq!(run.code, Some(2), "{}", run.stderr);
    assert_eq!(w.spawns("acme"), 0);
    assert_eq!(w.tree(), before);
}

/// "`[hooks] recipes = ["acme:zed"]` is the allowlist." / "An unlisted pick is
/// `hook-not-allowed` with exit 2, before any spawn."
#[test]
fn a_recipe_that_recipes_does_not_list_is_refused_with_hook_not_allowed() {
    let w = World::new(
        &[Plugin::new("acme").recipe("kit", &["zed"])],
        &config(&["acme"], &[], ""),
    );
    w.plan("acme", "kit", &[write("zed.md", "zed\n")]);
    let before = w.tree();
    w.setup(&["acme:zed", "--apply"])
        .assert_refused("hook-not-allowed");
    assert_eq!(w.spawns("acme"), 0);
    assert_eq!(w.tree(), before);
}

/// "`setup <p>:<harness>` needs the recipe hook in `recipes`." (boundary: another recipe of
/// the same plugin is listed, but not the one that claims the harness; the listed route
/// refuses the claim with `config-hook-unclaimed`, and nothing starts)
#[test]
fn a_listed_sibling_hook_does_not_allow_the_recipe_that_claims_the_harness() {
    let w = World::new(
        &[Plugin::new("acme")
            .recipe("kit", &["zed"])
            .recipe("vim", &["vim"])],
        &config(&["acme"], &["acme:vim"], ""),
    );
    w.plan("acme", "kit", &[write("zed.md", "zed\n")]);
    w.setup(&["acme:zed", "--apply"])
        .assert_refused("config-hook-unclaimed");
    assert_eq!(w.spawns("acme"), 0);
    assert!(!w.exists("zed.md"));
}

/// "each extractor or recipe claim (`suffixes`, `harnesses`) covers the mapped value" / "A
/// failed check stops the command with its code and exit 2 before any document is linted.
/// The codes are ... `config-hook-unclaimed`".
#[test]
fn a_harness_that_the_listed_recipe_does_not_claim_is_refused_with_config_hook_unclaimed() {
    let w = World::new(
        &[Plugin::new("acme").recipe("kit", &["vim"])],
        &config(&["acme"], &["acme:kit"], ""),
    );
    w.plan("acme", "kit", &[write("zed.md", "zed\n")]);
    w.setup(&["acme:zed", "--apply"])
        .assert_refused("config-hook-unclaimed");
    assert_eq!(w.spawns("acme"), 0);
    assert!(!w.exists("zed.md"));
}

/// "`[hooks.options."acme:zed"]` becomes `RecipeParams.options`."
#[test]
fn the_options_table_of_the_recipe_is_sent_as_options() {
    let w = World::new(
        &[Plugin::new("acme").recipe("kit", &["zed"])],
        &config(
            &["acme"],
            &["acme:kit"],
            "\n[hooks.options.\"acme:kit\"]\nmode = \"strict\"\nlevel = 3\n",
        ),
    );
    w.plan("acme", "kit", &[]);
    w.setup(&["acme:zed"]).assert_ok();
    let req = w.requests("acme");
    assert_eq!(req.len(), 1, "{req:?}");
    assert_eq!(req[0]["options"], json!({"mode": "strict", "level": 3}));
}

/// "`[hooks.options."acme:zed"]` becomes `RecipeParams.options`." (boundary: nested tables are
/// sent as nested objects, and a later layer overrides one leaf without dropping its siblings)
#[test]
fn nested_options_are_sent_as_one_object_across_config_layers() {
    let top = config(
        &["acme"],
        &["acme:kit"],
        "\n[hooks.options.\"acme:kit\"]\ntop = \"é\"\n[hooks.options.\"acme:kit\".nested]\nover = 2\nlist = [1, 2]\n\
         [hooks.options.\"acme:kit\".nested.deep]\nleaf = true\n",
    );
    let w = World::new(
        &[Plugin::new("acme").recipe("kit", &["zed"])],
        &format!("extends = [\"base.toml\"]\n{top}"),
    );
    w.put(
        "base.toml",
        "schema_version = 3\n[hooks.options.\"acme:kit\".nested]\nkeep = 1\nover = 1\n",
    );
    w.plan("acme", "kit", &[]);
    w.setup(&["acme:zed"]).assert_ok();
    let req = w.requests("acme");
    assert_eq!(req.len(), 1, "{req:?}");
    assert_eq!(
        req[0]["options"],
        json!({
            "top": "é",
            "nested": {"keep": 1, "over": 2, "list": [1, 2], "deep": {"leaf": true}}
        })
    );
}

/// "`[hooks.options."<p>:<h>"]` enables nothing. A table for a hook that `reporters` or
/// `recipes` does not list is `config-hook-options-invalid`."
#[test]
fn an_options_table_for_an_unlisted_recipe_is_refused_and_enables_nothing() {
    let w = World::new(
        &[Plugin::new("acme").recipe("kit", &["zed"])],
        &config(
            &["acme"],
            &[],
            "\n[hooks.options.\"acme:kit\"]\nmode = \"strict\"\n",
        ),
    );
    w.plan("acme", "kit", &[write("zed.md", "zed\n")]);
    let before = w.tree();
    w.setup(&["acme:zed", "--apply"])
        .assert_refused("config-hook-options-invalid");
    assert_eq!(w.spawns("acme"), 0);
    assert_eq!(w.tree(), before);
}

/// "its trust hash is authorized ... Only `Trusted` and `TrustedByEnv` pass. `Untrusted` is
/// `plugin-untrusted`" / "A failure exits 2 before any spawn."
#[test]
fn an_untrusted_recipe_plugin_is_refused_with_plugin_untrusted_before_any_spawn() {
    let w = World::new(
        &[Plugin::new("acme").recipe("kit", &["zed"]).untrusted()],
        &config(&["acme"], &["acme:kit"], ""),
    );
    w.plan("acme", "kit", &[write("zed.md", "zed\n")]);
    let before = w.tree();
    w.setup(&["acme:zed", "--apply"])
        .assert_refused("plugin-untrusted");
    assert_eq!(w.spawns("acme"), 0);
    assert_eq!(w.tree(), before);
}

/// "A plugin that declares `network = true` does not start offline, for any hook."
#[test]
fn a_network_recipe_plugin_does_not_start_offline() {
    let w = World::new(
        &[Plugin::new("acme").recipe("kit", &["zed"]).network()],
        &config(&["acme"], &["acme:kit"], ""),
    );
    w.plan("acme", "kit", &[write("zed.md", "zed\n")]);
    let before = w.tree();
    w.setup(&["--offline", "acme:zed", "--apply"])
        .assert_refused("offline-network-needed");
    assert_eq!(w.spawns("acme"), 0);
    assert_eq!(w.tree(), before);
}

/// "A hook that the host routes and the reply omits fails each route to it with
/// `plugin-hook-missing`. That fails ... the whole command for a reporter or recipe."
#[test]
fn a_reply_that_omits_the_routed_recipe_fails_with_plugin_hook_missing() {
    let w = acme_kit();
    w.offer("acme", json!([]));
    let before = w.tree();
    w.setup(&["acme:zed", "--apply"])
        .assert_refused("plugin-hook-missing");
    assert_eq!(w.requests("acme").len(), 0);
    assert_eq!(w.tree(), before);
}

/// "A reply that lists a value outside the manifest's list for that hook is
/// `plugin-declaration-mismatch`."
#[test]
fn a_reply_that_claims_an_undeclared_harness_fails_with_plugin_declaration_mismatch() {
    let w = acme_kit();
    w.offer(
        "acme",
        json!([{"kind": "recipe", "id": "kit", "harnesses": ["zed", "vim"]}]),
    );
    let before = w.tree();
    w.setup(&["acme:zed", "--apply"])
        .assert_refused("plugin-declaration-mismatch");
    assert_eq!(w.requests("acme").len(), 0);
    assert_eq!(w.tree(), before);
}
