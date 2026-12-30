//! Per-file hooks (config.md, section 1.3.5): each input takes `[[plugins]]`, `[hooks]` and
//! `[formats]` from its own effective config, and a file of a mapped suffix is selected only under
//! a config that maps it.
//!
//! PR-justified: each case runs a code plugin through the installed binary, which is the
//! contract; a PR that changes hook routing must catch a regression before merge. The cases
//! named `heavy_` or `nightly_` take 1 s or more, so they run in the merge queue or nightly
//! (`.config/nextest.toml`).
#![cfg(unix)]
#![allow(
    clippy::format_push_string,
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::hooks_s2_support;
use crate::support;
use slopvac_fs::fork_fence::FencedCommand as _;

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
fn heavy_a_child_config_scores_its_own_files_with_its_own_hook() {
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
fn heavy_a_child_mapped_suffix_selects_only_the_files_of_its_config() {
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

/// The paths of the documents of `run`.
fn documents(run: &hooks_s2_support::Run) -> Vec<&str> {
    run.report["documents"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["path"].as_str())
        .collect()
}

/// The `(code, path)` of each notice of `run`.
fn notices(run: &hooks_s2_support::Run) -> Vec<(&str, &str)> {
    run.report["notices"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|n| Some((n["code"].as_str()?, n["path"].as_str()?)))
        .collect()
}

/// A named link of a mapped suffix is selected under the config of the file it resolves to,
/// and matched by its own name (config.md, section 1.3.4). Only the root config maps `.adoc`.
/// `c/link.adoc` points to `page.adoc` at the root: it is read through the root's extractor.
/// `back.adoc` points to `c/page.adoc`, whose config maps nothing: it is skipped with a reason.
/// A report shows each link by the path it resolves to.
#[test]
fn heavy_a_named_link_into_a_mapping_config_is_selected_by_its_target() {
    let world = World::new(
        &[extractor("asciidoc", &[".adoc"])],
        &config("", "[hooks.extractors]\n\".adoc\" = \"acme:asciidoc\"\n"),
    );
    world.trust();
    world.child("c", "");
    world.script(&json!({"hooks": {"asciidoc": {"default": {"segments": [
        {"span": {"start": 0, "end": 4}, "context": "prose"}
    ]}}}}));
    world.write("page.adoc", "text\n");
    world.write("c/page.adoc", "text\n");
    std::os::unix::fs::symlink("../page.adoc", world.project().join("c/link.adoc")).unwrap();
    std::os::unix::fs::symlink("c/page.adoc", world.project().join("back.adoc")).unwrap();

    let run = world.lint(&["c/link.adoc", "back.adoc"]);

    assert_eq!(
        documents(&run),
        ["page.adoc"],
        "{}\n{}",
        run.report,
        run.stderr
    );
    assert_eq!(world.requests("extractor/extract").len(), 1);
    assert_eq!(notices(&run), [("input-unsupported", "c/page.adoc")]);
}

/// The reverse of [`heavy_a_named_link_into_a_mapping_config_is_selected_by_its_target`]: only `c/`
/// maps `.adoc`. `link.adoc` at the root points to `c/page.adoc` and is read through the child's
/// extractor; `c/back.adoc` points to `page.adoc` at the root and is skipped with a reason.
#[test]
fn heavy_a_named_link_out_of_a_mapping_config_is_skipped_by_its_target() {
    let world = World::new(&[extractor("asciidoc", &[".adoc"])], &config("", ""));
    world.trust();
    world.child("c", "[hooks.extractors]\n\".adoc\" = \"acme:asciidoc\"\n");
    world.script(&json!({"hooks": {"asciidoc": {"default": {"segments": [
        {"span": {"start": 0, "end": 4}, "context": "prose"}
    ]}}}}));
    world.write("page.adoc", "text\n");
    world.write("c/page.adoc", "text\n");
    std::os::unix::fs::symlink("c/page.adoc", world.project().join("link.adoc")).unwrap();
    std::os::unix::fs::symlink("../page.adoc", world.project().join("c/back.adoc")).unwrap();

    let run = world.lint(&["link.adoc", "c/back.adoc"]);

    assert_eq!(
        documents(&run),
        ["c/page.adoc"],
        "{}\n{}",
        run.report,
        run.stderr
    );
    assert_eq!(world.requests("extractor/extract").len(), 1);
    assert_eq!(notices(&run), [("input-unsupported", "page.adoc")]);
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

/// Hooks run config by config, in the order of each config's first input (config.md, section
/// 1.3.5). The root config and `c/` each route the scorer;
/// for the operands `x.md c/x.md y.md`, the scorer reads the root's `x.md` and `y.md`, which
/// share one settings group, then `c/x.md`, and each config starts its own plugin process once.
#[test]
fn heavy_hooks_run_config_by_config_in_the_order_of_each_configs_first_input() {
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

/// The hooks of one config see its inputs one at a time, in an order that the inputs and their
/// settings decide and the thread count does not change; input order is not promised (config.md,
/// section 1.3.5). One config has two settings groups, by locale, and a file of a mapped suffix between
/// them; the scorer reads every input once, in one order at 1 and at 8 threads.
#[test]
fn heavy_the_hook_order_of_one_config_does_not_follow_the_thread_count() {
    let tail = "[[hooks.scorers]]\nhook = \"acme:quality\"\n\n\
                [hooks.extractors]\n\".adoc\" = \"acme:asciidoc\"\n\n\
                [[overrides]]\nfiles = [\"g2/**\"]\nlocale = \"en-US\"\n";
    let world = World::new(
        &[scorer("quality"), extractor("asciidoc", &[".adoc"])],
        &config("locale = \"en-GB\"", tail),
    );
    world.trust();
    let adoc = "Words three.\n";
    world.script(&json!({"hooks": {
        "quality": {"default": {"score": 42.5}},
        "asciidoc": {"default": {"segments": [
            {"span": {"start": 0, "end": adoc.len() - 1}, "context": "prose"}
        ]}}
    }}));
    world.write("a.md", "# Title\n\nWords one.\n");
    world.write("g2/b.md", "# Title\n\nWords two.\n");
    world.write("d.adoc", adoc);
    world.write("c.md", "# Title\n\nWords four.\n");
    let operands = ["a.md", "g2/b.md", "d.adoc", "c.md"];
    let order = |threads: usize| {
        std::fs::remove_file(world.logs().join("requests.jsonl")).ok();
        let run = world.lint_threads(threads, &operands);
        assert_eq!(run.code, Some(0), "{}\n{}", run.report, run.stderr);
        world
            .documents("scorer/score")
            .iter()
            .filter_map(|d| d["text"].as_str())
            .filter_map(|t| t.split_whitespace().last().map(str::to_owned))
            .collect::<Vec<String>>()
    };

    let one = order(1);

    let mut each = one.clone();
    each.sort();
    assert_eq!(each, ["four.", "one.", "three.", "two."]);
    assert_eq!(order(8), one);
}

/// Offline for document hooks is the strictest of the run's participating configs (config.md,
/// section 1.3.5). The plugin declares `network = true`. The root config sets `offline = true`
/// and lists no plugin; `c/` is online and routes the scorer. In either operand order the
/// scorer does not start, `c/x.md` is incomplete with `offline-network-needed`, and `x.md` is
/// still linted.
#[rstest::rstest]
#[case::root_first(&["x.md", "c/x.md"])]
#[case::child_first(&["c/x.md", "x.md"])]
fn heavy_an_offline_root_config_starts_no_network_plugin_of_an_online_child(
    #[case] operands: &[&str],
) {
    let world = World::networked(&[scorer("quality")], &config("", ""));
    world.trust();
    world.child("c", "[[hooks.scorers]]\nhook = \"acme:quality\"\n");
    world.write_config("schema_version = 3\n\n[network]\noffline = true\n");
    world.script(&json!({
        "requires_network": true,
        "hooks": {"quality": {"default": {"score": 42.5}}}
    }));
    world.write("c/x.md", "# Title\n\nPlain words.\n");
    world.write("x.md", "# Title\n\nPlain words.\n");

    let run = world.lint(operands);

    assert_eq!(run.code, Some(2), "{}\n{}", run.report, run.stderr);
    assert!(
        run.reported("c/x.md", "offline-network-needed"),
        "{}\n{}",
        run.report,
        run.stderr
    );
    assert_eq!(run.doc("x.md")["path"], "x.md");
    assert_eq!(world.spawns(), 0);
    assert_eq!(world.requests("scorer/score").len(), 0);
}

/// A route that one config cannot call makes only that config's inputs incomplete (config.md,
/// section 1.3.4). The root config scores `x.md`; `c/` routes a scorer that the plugin does not
/// declare, so `c/x.md` is incomplete and `x.md` is still scored.
#[test]
fn heavy_a_child_route_that_fails_its_check_leaves_the_root_inputs_scored() {
    let route = "[[hooks.scorers]]\nhook = \"acme:quality\"\n";
    let world = World::new(&[scorer("quality")], &config("", route));
    world.trust();
    world.child("c", "[[hooks.scorers]]\nhook = \"acme:missing\"\n");
    world.script(&json!({"hooks": {"quality": {"default": {"score": 42.5}}}}));
    world.write("c/x.md", "# Title\n\nPlain words.\n");
    world.write("x.md", "# Title\n\nPlain words.\n");

    let run = world.lint(&["c/x.md", "x.md"]);

    assert_eq!(run.code, Some(2), "{}\n{}", run.report, run.stderr);
    let codes: Vec<&str> = run.report["notices"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|n| n["code"].as_str())
        .collect();
    assert_eq!(codes, ["config-hook-unclaimed"], "{}", run.report);
    assert_eq!(
        run.doc("x.md")["plugin_scores"],
        json!([{"hook": "acme:quality", "score": 42.5, "status": "scored"}]),
        "{}",
        run.stderr
    );
    let paths: Vec<&str> = run.report["documents"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["path"].as_str())
        .collect();
    assert_eq!(paths, ["x.md"], "{}", run.report);
    assert_eq!(world.requests("scorer/score").len(), 1);
}

/// A named link that the suffix selection skips takes part under the config of its target
/// (config.md, section 1.3.5). The root config is online and routes the scorer of a plugin that
/// declares `network = true`; `link.adoc` at the root points to `off/page.adoc`, under an
/// offline config that maps no `.adoc`. In either operand order the link is skipped, its
/// target's offline config folds into the run, and the scorer does not start.
#[rstest::rstest]
#[case::root_first(&["x.md", "link.adoc"])]
#[case::link_first(&["link.adoc", "x.md"])]
fn heavy_a_skipped_named_link_takes_part_under_the_config_of_its_target(#[case] operands: &[&str]) {
    let world = World::networked(
        &[scorer("quality")],
        &config("", "[[hooks.scorers]]\nhook = \"acme:quality\"\n"),
    );
    world.trust();
    world.script(&json!({
        "requires_network": true,
        "hooks": {"quality": {"default": {"score": 42.5}}}
    }));
    world.write(
        "off/slopvac.toml",
        "schema_version = 3\n\n[network]\noffline = true\n",
    );
    world.write("off/page.adoc", "text\n");
    world.write("x.md", "# Title\n\nPlain words.\n");
    std::os::unix::fs::symlink("off/page.adoc", world.project().join("link.adoc")).unwrap();

    let run = world.lint(operands);

    assert_eq!(run.code, Some(2), "{}\n{}", run.report, run.stderr);
    assert!(
        run.reported("x.md", "offline-network-needed"),
        "{}\n{}",
        run.report,
        run.stderr
    );
    assert_eq!(notices(&run), [("input-unsupported", "off/page.adoc")]);
    assert_eq!(world.spawns(), 0);
    assert_eq!(world.requests("scorer/score").len(), 0);
}

/// `genre` loads only the genres of each config and calls no hook (review r2, P2). The config
/// is offline and routes the scorer of a plugin that declares `network = true`; `genre x.md`
/// still gives the genre that the front matter names, and the plugin never starts.
#[test]
fn genre_under_an_offline_config_with_a_network_scorer_gives_its_genre() {
    use slopvac_fs::fork_fence::FencedCommand as _;

    let world = World::networked(
        &[scorer("quality")],
        &config(
            "",
            "[network]\noffline = true\n\n[[hooks.scorers]]\nhook = \"acme:quality\"\n",
        ),
    );
    world.trust();
    world.script(&json!({
        "requires_network": true,
        "hooks": {"quality": {"default": {"score": 42.5}}}
    }));
    world.write(
        "x.md",
        "---\nslopvac:\n  v: 3\n  genre: core:reference\n---\n# Title\n\nPlain words.\n",
    );

    let out = world
        .slopvac()
        .args(["genre", "x.md"])
        .output_fenced()
        .expect("run");

    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{stdout}\n{stderr}");
    let first: Vec<&str> = stdout
        .lines()
        .next()
        .unwrap_or_default()
        .splitn(2, ": ")
        .collect();
    assert_eq!(first, ["x.md", "reference (explicit)"], "{stdout}");
    assert_eq!(world.spawns(), 0);
}

/// `genre` calls no hook when a mapped file is among its inputs either. The config is offline
/// and maps `.adoc` to the extractor of a plugin that declares `network = true`; `genre` still
/// gives the genre of `x.md`, refuses `page.adoc` as a file it does not classify, and the plugin
/// never starts.
#[test]
fn genre_refuses_a_mapped_input_and_calls_no_hook() {
    let world = World::networked(
        &[extractor("asciidoc", &[".adoc"])],
        &config(
            "",
            "[network]\noffline = true\n\n[hooks.extractors]\n\".adoc\" = \"acme:asciidoc\"\n",
        ),
    );
    world.trust();
    world.script(&json!({"requires_network": true}));
    world.write(
        "x.md",
        "---\nslopvac:\n  v: 3\n  genre: core:reference\n---\n# Title\n\nPlain words.\n",
    );
    world.write("page.adoc", "text\n");

    let out = world
        .slopvac()
        .args(["genre", "x.md", "page.adoc"])
        .output_fenced()
        .expect("run");

    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        (out.status.code(), stderr.as_ref()),
        (
            Some(2),
            "error[input-unsupported]: page.adoc: genre classifies plain-text files only, and \
             lint reads this one through an extractor\n"
        ),
        "{stdout}"
    );
    assert!(
        stdout.starts_with("x.md: reference (explicit)\n"),
        "{stdout}"
    );
    assert_eq!(world.spawns(), 0);
    assert_eq!(world.requests("extractor/extract").len(), 0);
}

/// Run git with `args` in the project of `world`, with no user or system config and no `GIT_`
/// variable of the test's own environment.
fn git(world: &World, args: &[&str]) {
    let mut command = std::process::Command::new("git");
    support::git::remove_git_variables(&mut command, std::env::vars_os().map(|(name, _)| name));
    let status = command
        .current_dir(world.project())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args(args)
        .status_fenced()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

/// A repository whose online root config routes the scorer of a plugin that declares
/// `network = true`, and whose `off/` has the config `off_config` and the file `off/y.md`. Both
/// are committed unchanged; `x.md` at the root gains a line.
fn diff_world(off_config: &str) -> World {
    let world = World::networked(
        &[scorer("quality")],
        &config("", "[[hooks.scorers]]\nhook = \"acme:quality\"\n"),
    );
    world.trust();
    world.script(&json!({
        "requires_network": true,
        "hooks": {"quality": {"default": {"score": 42.5}}}
    }));
    world.write("off/slopvac.toml", off_config);
    world.write("off/y.md", "# Title\n\nPlain words.\n");
    world.write("x.md", "# Title\n\nPlain words.\n");
    git(&world, &["init", "-q"]);
    git(&world, &["add", "."]);
    git(
        &world,
        &[
            "-c",
            "user.email=t@example.com",
            "-c",
            "user.name=T",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "-m",
            "base",
        ],
    );
    world.write("x.md", "# Title\n\nPlain words.\n\nA new line.\n");
    world
}

/// `slopvac lint --format json --diff-working-tree <operands>` in the project of `world`.
fn diff_lint(world: &World, operands: &[&str]) -> hooks_s2_support::Run {
    let mut command = world.slopvac();
    support::git::remove_git_variables(&mut command, std::env::vars_os().map(|(name, _)| name));
    let out = command
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args(["lint", "--format", "json", "--diff-working-tree"])
        .args(operands)
        .output_fenced()
        .unwrap();
    hooks_s2_support::Run::of(&out)
}

/// Review r3, P2: under `--diff-working-tree` a config counts for the network policy only
/// through the inputs that the diff scope keeps (config.md, section 1.3.5). `off/` is offline
/// and its file is unchanged; whether it is named as a file or as a directory, the run stays
/// online, and the network scorer of the root config scores the changed `x.md`.
#[rstest::rstest]
#[case::file_after(&["x.md", "off/y.md"])]
#[case::file_before(&["off/y.md", "x.md"])]
#[case::directory(&["x.md", "off"])]
fn heavy_an_unchanged_offline_operand_leaves_a_diff_scoped_run_online(#[case] operands: &[&str]) {
    let world = diff_world("schema_version = 3\n\n[network]\noffline = true\n");

    let run = diff_lint(&world, operands);

    assert_eq!(run.code, Some(0), "{}\n{}", run.report, run.stderr);
    assert_eq!(documents(&run), ["x.md"], "{}", run.report);
    assert_eq!(
        run.doc("x.md")["plugin_scores"],
        json!([{"hook": "acme:quality", "score": 42.5, "status": "scored"}]),
        "{}\n{}",
        run.report,
        run.stderr
    );
    assert_eq!(world.requests("scorer/score").len(), 1);
}

/// The unchanged offline config of [`heavy_an_unchanged_offline_operand_leaves_a_diff_scoped_run_online`]
/// still has its `core:` keys checked: its unknown category `core:nope` stops the run with
/// `config-unknown-category` before any plugin starts.
#[rstest::rstest]
#[case::file(&["x.md", "off/y.md"])]
#[case::directory(&["x.md", "off"])]
fn an_unchanged_offline_operand_keeps_its_core_keys_checked(#[case] operands: &[&str]) {
    let world = diff_world(
        "schema_version = 3\n\n[network]\noffline = true\n\n[categories]\n\"core:nope\" = \"off\"\n",
    );

    let run = diff_lint(&world, operands);

    assert_eq!(run.code, Some(2), "{}\n{}", run.report, run.stderr);
    let codes: Vec<&str> = run.report["notices"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|n| n["code"].as_str())
        .collect();
    assert_eq!(codes, ["config-unknown-category"], "{}", run.report);
    assert_eq!(world.spawns(), 0);
}

/// Review r4, P2: under `--diff-working-tree` an operand whose discovery fails still reports
/// its failure, but its config does not count for the network policy (config.md, section
/// 1.3.5): `off/missing.md` does not exist and `off/` is offline, and the network scorer of the
/// root config still scores the changed `x.md`.
#[test]
fn heavy_a_missing_operand_under_an_offline_config_leaves_a_diff_scoped_run_online() {
    let world = diff_world("schema_version = 3\n\n[network]\noffline = true\n");

    let run = diff_lint(&world, &["x.md", "off/missing.md"]);

    let codes: Vec<&str> = run.report["notices"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|n| n["code"].as_str())
        .collect();
    assert_eq!(codes, ["input-unreadable"], "{}", run.report);
    assert_eq!(documents(&run), ["x.md"], "{}", run.report);
    assert_eq!(
        run.doc("x.md")["plugin_scores"],
        json!([{"hook": "acme:quality", "score": 42.5, "status": "scored"}]),
        "{}\n{}",
        run.report,
        run.stderr
    );
    assert_eq!(world.requests("scorer/score").len(), 1);
}
