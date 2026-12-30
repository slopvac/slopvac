//! Per-file data plugins (config.md, section 1.3.5): in a run whose configs name no code route,
//! each input takes `[[plugins]]` from its own nearest config and that config's lock, and a
//! load that fails stops only the inputs of its config. Each case asserts on `--format json`.
//!
//! PR-justified: each case runs the installed binary over a tree of projects, which is the
//! contract under test; a PR that changes plugin loading must catch a regression before merge.
#![cfg(unix)]
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::support;
use slopvac_fs::fork_fence::FencedCommand as _;

use serde_json::Value;
use support::plugin_project::{Plugin, Run, Tree};

/// A document with the words of every plugin of these tests.
const DOC: &str = "# Title\n\nWe saw alphaword, betaword, betaone and betatwo here.\n";

/// The plugin finding of `run` for `path`, as `(rule id, message)`.
fn found(run: &Run, path: &str) -> Vec<(String, String)> {
    run.plugin_findings(path)
}

fn pair(rule: &str, message: &str) -> (String, String) {
    (rule.to_owned(), message.to_owned())
}

/// Two projects in one repository, each listing its own plugin: each file takes the rules of
/// its own config, from the repository root and from outside it.
#[test]
fn nested_plugins_give_each_file_its_own_rules() {
    let tree = Tree::new();
    tree.write("repo/.git/HEAD", "");
    tree.data_project("repo/a", "alpha", "alphaword");
    tree.data_project("repo/b", "beta", "betaword");
    tree.write("repo/a/x.md", DOC);
    tree.write("repo/b/y.md", DOC);
    fs_dir(&tree, "out");

    for (cwd, a, b) in [
        ("repo", "a/x.md", "b/y.md"),
        ("out", "../repo/a/x.md", "../repo/b/y.md"),
    ] {
        let run = tree.lint(cwd, &[a, b]);
        // A plugin finding is a warning, which leaves the gate passed.
        assert_eq!(run.code, Some(0), "{}: {}", cwd, run.report);
        let shown = |p: &str| {
            run.report["documents"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["path"] == p)
        };
        let (a_shown, b_shown) = if shown(a) {
            (a, b)
        } else {
            ("<external>/x.md", "<external>/y.md")
        };
        assert_eq!(
            found(&run, a_shown),
            [pair("alpha:c.r0", "alpha 1.0.0")],
            "{cwd}"
        );
        assert_eq!(
            found(&run, b_shown),
            [pair("beta:c.r0", "beta 1.0.0")],
            "{cwd}"
        );
    }
}

fn fs_dir(tree: &Tree, rel: &str) {
    std::fs::create_dir_all(tree.path(rel)).unwrap();
}

/// A config whose plugin load fails makes only its own inputs incomplete: `b/`'s plugin is not
/// trusted, so `b/y.md` is refused with `plugin-untrusted` once, and `a/x.md` still gets its
/// plugin's finding, in both operand orders.
#[test]
fn a_failed_set_leaves_the_inputs_of_other_configs_linted() {
    let tree = Tree::new();
    tree.data_project("a", "alpha", "alphaword");
    tree.project(
        "b",
        "",
        &["beta"],
        &[Plugin::new("beta", "betaword")],
        false,
    );
    tree.write("a/x.md", DOC);
    tree.write("b/y.md", DOC);
    tree.write("b/z.md", DOC);

    for operands in [
        ["a/x.md", "b/y.md", "b/z.md"],
        ["b/y.md", "b/z.md", "a/x.md"],
    ] {
        let run = tree.lint(".", &operands);
        assert_eq!(run.code, Some(2), "{}", run.report);
        assert_eq!(found(&run, "a/x.md"), [pair("alpha:c.r0", "alpha 1.0.0")]);
        assert!(
            !run.has_doc("b/y.md") && !run.has_doc("b/z.md"),
            "{}",
            run.report
        );
        let untrusted = run
            .codes()
            .iter()
            .filter(|c| *c == "plugin-untrusted")
            .count();
        assert_eq!(untrusted, 1, "one failure for the config: {}", run.report);
    }
}

/// `a/` and `b/` pin one top plugin `alpha` 1.0.0, which requires `beta`: `beta` 1.0.0 in `a/`
/// and 2.0.0 in `b/`. Each file gets the finding of its own closure, in both operand orders.
#[test]
fn a_shared_top_plugin_with_different_requirements_uses_each_closure() {
    let tree = Tree::new();
    for (project, version, word) in [("a", "1.0.0", "betaone"), ("b", "2.0.0", "betatwo")] {
        let alpha = Plugin {
            requires: &["beta"],
            ..Plugin::new("alpha", "alphaword")
        };
        let beta = Plugin {
            version,
            ..Plugin::new("beta", word)
        };
        tree.project(project, "", &["alpha"], &[alpha, beta], true);
        tree.write(&format!("{project}/doc.md"), DOC);
    }

    for operands in [["a/doc.md", "b/doc.md"], ["b/doc.md", "a/doc.md"]] {
        let run = tree.lint(".", &operands);
        assert_eq!(run.code, Some(0), "{}", run.report);
        assert_eq!(
            found(&run, "a/doc.md"),
            [
                pair("alpha:c.r0", "alpha 1.0.0"),
                pair("beta:c.r0", "beta 1.0.0")
            ]
        );
        assert_eq!(
            found(&run, "b/doc.md"),
            [
                pair("alpha:c.r0", "alpha 1.0.0"),
                pair("beta:c.r0", "beta 2.0.0")
            ]
        );
    }
}

/// `b/`'s lock entry is below the provenance floor that a verified sync recorded for it, and
/// `a/` loads the same plugin cleanly. `b/`'s input is refused with `lock-provenance-downgrade`
/// in both operand orders, and `a/`'s input lints.
#[test]
fn a_provenance_refusal_in_one_config_survives_a_clean_load_in_another() {
    let tree = Tree::new();
    for project in ["a", "b"] {
        tree.data_project(project, "beta", "betaword");
        tree.write(&format!("{project}/doc.md"), DOC);
    }
    // The floor of a signed OCI entry for `beta` in `b/`; its lock now names a path source.
    let floor = serde_json::json!({
        "schema_version": 1,
        "floors": [{
            "project": tree.canonical("b").display().to_string(),
            "id": "beta",
            "source_kind": "oci",
            "registry": "registry.example",
            "namespace": "acme",
            "key_id": "RWQ0000000000000",
        }],
    });
    tree.write("home/state/slopvac/provenance.json", &floor.to_string());

    for operands in [["a/doc.md", "b/doc.md"], ["b/doc.md", "a/doc.md"]] {
        let run = tree.lint(".", &operands);
        assert_eq!(run.code, Some(2), "{}", run.report);
        assert_eq!(found(&run, "a/doc.md"), [pair("beta:c.r0", "beta 1.0.0")]);
        assert!(!run.has_doc("b/doc.md"), "{}", run.report);
        assert!(
            run.codes()
                .contains(&"lock-provenance-downgrade".to_owned()),
            "{}",
            run.report
        );
    }
}

/// Compatibility assertion (review r4, P2 #4): validation emits two groups. A named config
/// that fails to load is reported at once, and the warnings of the configs that loaded follow
/// the whole group, so a failure under `z/` precedes a warning under `a/`. The operand is an
/// empty directory under `z/`: a config that does not load keeps the files of either mode, so
/// the operand `z` reaches `z/slopvac.toml`, and its failure is reported with that file
/// (config.md, section 1.3, and section 2, rule 12).
#[test]
fn heavy_a_named_config_failure_precedes_the_config_warnings() {
    let tree = Tree::new();
    tree.write(
        "a/slopvac.toml",
        "schema_version = 3\n[rules]\n\"core:nope.a\" = \"off\"\n",
    );
    tree.write("a/y.md", "# Title\n");
    tree.write("z/slopvac.toml", "schema_version = 3\nbogus = [\n");
    fs_dir(&tree, "z/empty");

    let run = tree.lint(".", &["a/y.md", "z/empty"]);

    let order: Vec<String> = run
        .codes()
        .into_iter()
        .filter(|code| code == "config-parse" || code == "config-unknown-rule")
        .collect();
    assert_eq!(
        order,
        ["config-parse", "config-unknown-rule"],
        "{}",
        run.report
    );
}

/// Compatibility assertion: each config's warnings come in the lexical order of its
/// directory, whatever the operand order, as before per-file plugins.
#[test]
fn config_warnings_keep_their_directory_order() {
    let tree = Tree::new();
    tree.write(
        "a/slopvac.toml",
        "schema_version = 3\n[rules]\n\"core:nope.a\" = \"off\"\n",
    );
    tree.write(
        "b/slopvac.toml",
        "schema_version = 3\n[rules]\n\"core:nope.b\" = \"off\"\n",
    );
    tree.write("a/y.md", "# Title\n");
    tree.write("b/x.md", "# Title\n");

    let run = tree.lint(".", &["b/x.md", "a/y.md"]);

    let unknown: Vec<String> = run.report["notices"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|n| n["code"] == "config-unknown-rule")
        .map(|n| n["data"]["rule"].as_str().unwrap_or_default().to_owned())
        .collect();
    assert_eq!(unknown, ["core:nope.a", "core:nope.b"], "{}", run.report);
}

/// Slice-3 boundary: every config of the tree is hook-free, so a nested config's data plugin
/// applies to its file when the run starts at the root, whose own config lists another plugin.
#[test]
fn slice3_a_nested_data_plugin_applies_in_a_data_plugin_run() {
    let tree = Tree::new();
    tree.data_project(".", "alpha", "alphaword");
    tree.data_project("c", "beta", "betaword");
    tree.write("c/x.md", DOC);
    tree.write("doc.md", DOC);

    let run = tree.lint(".", &["c/x.md", "doc.md"]);

    assert_eq!(run.code, Some(0), "{}", run.report);
    assert_eq!(found(&run, "c/x.md"), [pair("beta:c.r0", "beta 1.0.0")]);
    assert_eq!(found(&run, "doc.md"), [pair("alpha:c.r0", "alpha 1.0.0")]);
}

/// `lint` reads no config in its preflight (config.md, section 2.2), so a config in the working
/// directory that does not parse and governs no input does not stop the run.
#[test]
fn a_broken_cwd_config_does_not_stop_lint() {
    let tree = Tree::new();
    tree.write("cwd/slopvac.toml", "schema_version = 3\nbogus = [\n");
    tree.data_project("p", "beta", "betaword");
    tree.write("p/doc.md", DOC);

    let run = tree.lint("cwd", &["../p/doc.md"]);

    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert_eq!(
        found(&run, "<external>/doc.md"),
        [pair("beta:c.r0", "beta 1.0.0")],
        "{}",
        run.report
    );
    assert!(
        !run.codes().contains(&"config-parse".to_owned()),
        "{}",
        run.report
    );
}

/// `--explain-config` names the plugin set of each input: the config whose list loaded, with
/// each plugin and the digest its lock pins, and `null` for an input under no config.
#[test]
fn explain_config_names_the_plugin_set_of_each_input() {
    let tree = Tree::new();
    tree.data_project("a", "alpha", "alphaword");
    tree.write("b/slopvac.toml", "schema_version = 3\n");
    tree.write("a/x.md", DOC);
    tree.write("b/y.md", DOC);
    tree.write("c/.git/HEAD", "");
    tree.write("c/z.md", DOC);
    let lock = std::fs::read_to_string(tree.path("a/.slopvac/plugins.lock")).unwrap();
    let digest = lock
        .lines()
        .find_map(|l| l.strip_prefix("digest = \""))
        .unwrap()
        .trim_end_matches('"')
        .to_owned();

    let run = tree.run(
        ".",
        &[
            "lint",
            "--explain-config",
            "--format",
            "json",
            "a/x.md",
            "b/y.md",
            "c/z.md",
        ],
    );

    assert_eq!(run.code, Some(0), "{}", run.text);
    let sets: Vec<Value> = run.report["inputs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["plugin_set"].clone())
        .collect();
    assert_eq!(
        sets,
        [
            serde_json::json!({"config": "a/slopvac.toml", "plugins": [{"id": "alpha", "digest": digest}]}),
            serde_json::json!({"config": null, "plugins": []}),
            serde_json::json!({"config": null, "plugins": []}),
        ]
    );
}

/// `genre` takes the plugins of each file's own config (config.md, section 1.3.5), and its
/// preflight reads no config: from a third directory whose own config does not parse, `a/x.md`
/// and `b/y.md` each name a genre of their own plugin, and neither is refused. Each file is
/// shown as `lint` shows it, outside the working directory as `<external>/`.
#[test]
fn genre_takes_the_plugins_of_each_files_own_config() {
    let tree = Tree::new();
    for (project, id) in [("a", "alpha"), ("b", "beta")] {
        let plugin = Plugin {
            provides: "genres = [\"genres/g.yaml\"]",
            files: &[("genres/g.yaml", "schema_version: 3\nid: g\n")],
            ..Plugin::new(id, "unusedword")
        };
        tree.project(project, "", &[id], &[plugin], true);
    }
    tree.write(
        "a/x.md",
        "---\nslopvac:\n  v: 3\n  genre: alpha:g\n---\n# Title\n",
    );
    tree.write(
        "b/y.md",
        "---\nslopvac:\n  v: 3\n  genre: beta:g\n---\n# Title\n",
    );
    tree.write("third/slopvac.toml", "schema_version = 3\nbogus = [\n");

    let run = tree.run("third", &["genre", "../a/x.md", "../b/y.md"]);

    assert_eq!(run.code, Some(0), "{}\n{}", run.text, run.stderr);
    let chosen: Vec<(&str, &str)> = run
        .text
        .lines()
        .filter(|line| !line.starts_with(' '))
        .filter_map(|line| line.split_once(": "))
        .collect();
    assert_eq!(
        chosen,
        [
            ("<external>/x.md", "alpha:g (explicit)"),
            ("<external>/y.md", "beta:g (explicit)")
        ],
        "{}",
        run.text
    );
}

/// Review r3, P2: a nearest config that does not parse stops only the files under it
/// (config.md, section 2.2). `ok/x.md` sits under a config that loads and `bad/y.md` under one
/// that does not; in either operand order `genre` prints the genre of `ok/x.md`, reports the
/// parse failure of `bad/` once on standard error, and exits 2.
#[rstest::rstest]
#[case::healthy_first(&["x.md", "../bad/y.md"])]
#[case::broken_first(&["../bad/y.md", "x.md"])]
fn genre_reports_a_healthy_file_beside_a_file_under_a_broken_config(#[case] files: &[&str]) {
    let tree = Tree::new();
    tree.write("ok/slopvac.toml", "schema_version = 3\n");
    tree.write("ok/x.md", "# Title\n\nPlain words.\n");
    tree.write("bad/slopvac.toml", "schema_version = 3\nbogus = [\n");
    tree.write("bad/y.md", "# Title\n\nPlain words.\n");

    let run = tree.run("ok", &[&["genre"][..], files].concat());

    assert_eq!(run.code, Some(2), "{}\n{}", run.text, run.stderr);
    assert_eq!(chosen_paths(&run), ["x.md"], "{}", run.text);
    assert_eq!(error_codes(&run.stderr), ["config-parse"], "{}", run.stderr);
}

/// A config that parses but names an unknown category is refused as one that does not parse
/// is, by `genre`: only the files under it have no result. `lint` is refused for the whole run.
#[rstest::rstest]
#[case::healthy_first(&["x.md", "../bad/y.md"])]
#[case::broken_first(&["../bad/y.md", "x.md"])]
fn genre_and_lint_beside_a_file_under_a_config_with_an_unknown_category(#[case] files: &[&str]) {
    let tree = Tree::new();
    tree.write("ok/slopvac.toml", "schema_version = 3\n");
    tree.write("ok/x.md", "# Title\n\nPlain words.\n");
    tree.write(
        "bad/slopvac.toml",
        "schema_version = 3\n\n[categories]\ndoes-not-exist = \"error\"\n",
    );
    tree.write("bad/y.md", "# Title\n\nPlain words.\n");

    let genre = tree.run("ok", &[&["genre"][..], files].concat());

    assert_eq!(genre.code, Some(2), "{}\n{}", genre.text, genre.stderr);
    assert_eq!(chosen_paths(&genre), ["x.md"], "{}", genre.text);
    assert_eq!(
        error_codes(&genre.stderr),
        ["config-unknown-category"],
        "{}",
        genre.stderr
    );

    let lint = tree.lint("ok", files);
    assert_eq!(lint.code, Some(2), "{}\n{}", lint.text, lint.stderr);
    assert_eq!(
        error_codes(&lint.stderr),
        ["config-unknown-category"],
        "{}",
        lint.stderr
    );
    assert_eq!(
        lint.report["documents"],
        serde_json::json!([]),
        "{}",
        lint.text
    );
    let notices: Vec<&str> = lint.report["notices"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|n| n["code"].as_str())
        .collect();
    assert_eq!(notices, ["config-unknown-category"], "{}", lint.text);
}

/// A config that excludes every input under it is reached by none, so only its `core:` keys are
/// checked. `genre` records a refusal there without stopping the other inputs. `lint` is
/// refused for the whole run.
#[test]
fn genre_reports_a_healthy_file_beside_an_excluded_file_under_an_unknown_core_category() {
    let tree = Tree::new();
    tree.write("ok/x.md", "# Title\n\nPlain words.\n");
    tree.write(
        "out/slopvac.toml",
        &format!(
            "schema_version = 3\nexclude = [\"y.md\"]\n\n[categories]\n\"core:nope\" = \"off\"\n{GAMMA}"
        ),
    );
    tree.write("out/y.md", "# Title\n\nPlain words.\n");

    let run = tree.run("ok", &["genre", "x.md", "../out/y.md"]);

    assert_eq!(run.code, Some(2), "{}\n{}", run.text, run.stderr);
    assert_eq!(chosen_paths(&run), ["x.md"], "{}", run.text);
    assert_eq!(
        error_codes(&run.stderr),
        ["config-unknown-category"],
        "{}",
        run.stderr
    );

    let lint = tree.lint("ok", &["x.md", "../out/y.md"]);
    assert_eq!(lint.code, Some(2), "{}\n{}", lint.text, lint.stderr);
    assert_eq!(
        error_codes(&lint.stderr),
        ["config-unknown-category"],
        "{}",
        lint.stderr
    );
    assert_eq!(
        lint.report["documents"],
        serde_json::json!([]),
        "{}",
        lint.text
    );
}

/// The paths `genre` gave a result for.
fn chosen_paths(run: &Run) -> Vec<&str> {
    run.text
        .strip_suffix(run.stderr.as_str())
        .unwrap_or(&run.text)
        .lines()
        .filter(|line| !line.starts_with(' '))
        .filter_map(|line| line.split_once(": ").map(|(path, _)| path))
        .collect()
}

/// The code of each `error[..]` line of standard error.
fn error_codes(stderr: &str) -> Vec<&str> {
    stderr
        .lines()
        .filter_map(|line| line.strip_prefix("error["))
        .filter_map(|rest| rest.split_once(']').map(|(code, _)| code))
        .collect()
}

/// `validate` checks each document's genre against the plugins of its own config: from a
/// third directory, `a/x.md` and `b/y.md` each name a genre of their own plugin, and neither
/// is refused, and `lint` and `genre` read each as explicit. With `--config a/slopvac.toml`,
/// `b/y.md` takes `a/`'s plugins, and its genre is unknown.
#[test]
fn heavy_validate_two_documents_from_outside_both_projects_checks_each_genre_against_its_own_plugin()
 {
    let tree = Tree::new();
    for (project, id) in [("a", "alpha"), ("b", "beta")] {
        let plugin = Plugin {
            provides: "genres = [\"genres/g.yaml\"]",
            files: &[("genres/g.yaml", "schema_version: 3\nid: g\n")],
            ..Plugin::new(id, "unusedword")
        };
        tree.project(project, "", &[id], &[plugin], true);
    }
    tree.write(
        "a/x.md",
        "---\nslopvac:\n  v: 3\n  genre: alpha:g\n---\n# Title\n",
    );
    tree.write(
        "b/y.md",
        "---\nslopvac:\n  v: 3\n  genre: beta:g\n---\n# Title\n",
    );
    fs_dir(&tree, "third");

    let own = tree.run("third", &["validate", "../a/x.md", "../b/y.md"]);
    let forced = tree.run(
        "third",
        &[
            "validate",
            "--config",
            "../a/slopvac.toml",
            "../a/x.md",
            "../b/y.md",
        ],
    );

    assert_eq!(own.code, Some(0), "{}", own.text);
    assert_eq!(forced.code, Some(1), "{}", forced.text);
    assert!(forced.text.contains("y.md"), "{}", forced.text);

    // `lint` and `genre` read each document under its own config's plugins as `validate`
    // does: both name the genre of their own plugin, and neither is refused.
    let both = [
        ("alpha:g".to_owned(), "explicit".to_owned()),
        ("beta:g".to_owned(), "explicit".to_owned()),
    ];
    let lint = tree.lint("third", &["../a/x.md", "../b/y.md"]);
    assert_eq!(lint.code, Some(0), "{}", lint.text);
    let linted: Vec<(String, String)> = lint.report["documents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| {
            let text = |key: &str| d["genre"][key].as_str().unwrap_or_default().to_owned();
            (text("id"), text("source"))
        })
        .collect();
    assert_eq!(linted, both, "{}", lint.report);
    let genre = tree.run("third", &["genre", "../a/x.md", "../b/y.md"]);
    assert_eq!(genre.code, Some(0), "{}", genre.text);
    assert_eq!(genre_choices(&genre.text), both, "{}", genre.text);
}

/// The `(genre, source)` of each file in the text of `slopvac genre`, in output order: each
/// file's line is `<path>: <genre> (<source>)`, and its detail lines are indented.
fn genre_choices(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter(|l| !l.starts_with(' ') && l.ends_with(')'))
        .filter_map(|l| {
            let (_, choice) = l.rsplit_once(": ")?;
            let (id, source) = choice.strip_suffix(')')?.split_once(" (")?;
            Some((id.to_owned(), source.to_owned()))
        })
        .collect()
}

/// `validate` from a working directory whose config does not parse still checks a document's
/// plugin genre, with the genre-only load: the document's config also maps `.docx` to a hook
/// of an untrusted code plugin, and no route is preflighted and the plugin never starts. A
/// genre that no plugin provides is still refused, which shows that the genre check ran.
#[test]
fn validate_from_a_broken_cwd_checks_a_plugin_genre_without_a_route_preflight() {
    use std::os::unix::fs::PermissionsExt;

    let tree = Tree::new();
    tree.write("cwd/slopvac.toml", "schema_version = 3\nbogus = [\n");
    let genre = Plugin {
        provides: "genres = [\"genres/g.yaml\"]",
        files: &[("genres/g.yaml", "schema_version: 3\nid: g\n")],
        ..Plugin::new("alpha", "unusedword")
    };
    let alpha = tree.plugin("p/plugins/alpha", &genre, true);
    let marker = tree.path("started");
    tree.write(
        "p/plugins/stub/slopvac-plugin.toml",
        "schema_version = 3\nid = \"stub\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
         kind = \"code\"\n[provides]\n[plugin]\ncommand = \"bin/stub\"\nnetwork = false\n\
         hooks = [{ kind = \"binary-extractor\", id = \"read\", formats = [\"docx\"] }]\n\
         features = { required = [], optional = [] }\n",
    );
    tree.write(
        "p/plugins/stub/bin/stub",
        &format!("#!/bin/sh\ntouch '{}'\n", marker.display()),
    );
    tree.write("p/plugins/stub/.slopvac-exec", "bin/stub\n");
    std::fs::set_permissions(
        tree.path("p/plugins/stub/bin/stub"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let stub = slopvac_plugins::extract::tree_hash_as(
        &tree.path("p/plugins/stub"),
        slopvac_plugins::extract::ExecSource::Modes,
    )
    .unwrap();
    tree.write(
        "p/slopvac.toml",
        "schema_version = 3\n\n[formats]\ndocx = \"stub:read\"\n\n\
         [[plugins]]\nid = \"alpha\"\nsource = \"plugins/alpha\"\n\n\
         [[plugins]]\nid = \"stub\"\nsource = \"plugins/stub\"\n",
    );
    tree.write(
        "p/.slopvac/plugins.lock",
        &format!(
            "schema_version = 3\n\n[[plugins]]\nid = \"alpha\"\nkind = \"data\"\n\
             version = \"1.0.0\"\nslopvac_api = 1\nsource = \"plugins/alpha\"\n\
             digest = \"{alpha}\"\n\n[[plugins]]\nid = \"stub\"\nkind = \"code\"\n\
             version = \"1.0.0\"\nslopvac_api = 1\nsource = \"plugins/stub\"\n\
             digest = \"{stub}\"\n"
        ),
    );
    tree.write(
        "p/x.md",
        "---\nslopvac:\n  v: 3\n  genre: alpha:g\n---\n# Title\n",
    );
    tree.write(
        "p/y.md",
        "---\nslopvac:\n  v: 3\n  genre: nosuch:g\n---\n# Title\n",
    );

    let good = tree.run("cwd", &["validate", "../p/x.md"]);
    let control = tree.run("cwd", &["validate", "../p/y.md"]);

    assert_eq!(good.code, Some(0), "{}", good.text);
    assert!(!good.text.contains("plugin-untrusted"), "{}", good.text);
    assert_eq!(control.code, Some(1), "{}", control.text);
    assert!(!marker.exists(), "the code plugin started");
}

/// `review` reads `[review]` from the config of the revised file, not from the config of the
/// working directory: a cwd config that does not load stops nothing, and its `[review]` table
/// does not apply (config.md, section 2, rule 15).
#[test]
fn review_reads_the_config_of_the_revised_file() {
    let tree = Tree::new();
    tree.write("cwd/slopvac.toml", "schema_version = 3\n[review\n");
    tree.write(
        "p/slopvac.toml",
        "schema_version = 3\n\n[review]\nauthor_model = \"claude-sonnet-5-5\"\n",
    );
    tree.write("q/slopvac.toml", "schema_version = 3\n");
    for dir in ["p", "q"] {
        tree.write(
            &format!("{dir}/old.md"),
            "# Cache\n\nThe cache holds 10 entries. It evicts the oldest entry first.\n",
        );
        tree.write(
            &format!("{dir}/new.md"),
            "# Cache\n\nThe cache holds 20 entries. It evicts the least recently used entry first.\n",
        );
    }
    let review = |dir: &str| {
        tree.run(
            "cwd",
            &[
                "review",
                &format!("../{dir}/new.md"),
                "--original",
                &format!("../{dir}/old.md"),
                "--dry-run",
                "--reviewer-model",
                "claude-sonnet-5-5",
            ],
        )
    };

    let nested = review("p");
    let control = review("q");
    let explicit = tree.run(
        "cwd",
        &[
            "review",
            "../q/new.md",
            "--original",
            "../q/old.md",
            "--dry-run",
            "--reviewer-model",
            "claude-sonnet-5-5",
            "--config",
            "../p/slopvac.toml",
        ],
    );

    assert_eq!(nested.code, Some(0), "{}", nested.text);
    assert!(
        nested.codes().contains(&"review-model-same".to_owned()),
        "{}",
        nested.report
    );
    assert_eq!(control.code, Some(0), "{}", control.text);
    assert!(
        !control.codes().contains(&"review-model-same".to_owned()),
        "{}",
        control.report
    );
    // `--config` wins over the config of the revised file (config.md, section 2, rule 6).
    assert_eq!(explicit.code, Some(0), "{}", explicit.text);
    assert!(
        explicit.codes().contains(&"review-model-same".to_owned()),
        "{}",
        explicit.report
    );
}

/// `review` routes the provider and offline mode through the config of the revised file: from
/// a working directory whose config names no provider and is offline, the recording provider
/// of the revised file's online config gets the one request; with the two `[network]` settings
/// swapped, the run is offline and the provider never starts.
#[test]
fn heavy_review_takes_the_provider_and_offline_mode_of_the_revised_files_config() {
    use crate::review_plugin::{World, configured, stderr};
    let docs = (
        "# Cache\n\nThe cache holds 10 entries. It evicts the oldest entry first.\n",
        "# Cache\n\nThe cache holds 20 entries. It evicts the least recently used entry first. Reads refresh an entry.\n",
    );
    let world = World::new(docs, &configured());
    world.trust();
    let cwd = world.project().join("elsewhere");
    std::fs::create_dir_all(&cwd).unwrap();
    let cwd_config = |offline: bool| {
        std::fs::write(
            cwd.join("slopvac.toml"),
            format!("schema_version = 3\n\n[network]\noffline = {offline}\n"),
        )
        .unwrap();
    };
    let review = || {
        world
            .slopvac()
            .current_dir(&cwd)
            .args(["review", "../new.md", "--original", "../old.md"])
            .output()
            .unwrap()
    };
    world.script(&serde_json::json!({"text": {"1": "first", "2": "second"}}));

    cwd_config(true);
    let routed = review();
    let requests = world.requests().len();
    let spawns = world.spawns();
    cwd_config(false);
    world.write_config(&format!("{}\n[network]\noffline = true\n", configured()));
    let offline = review();

    assert_eq!(routed.status.code(), Some(0), "{}", stderr(&routed));
    assert_eq!(requests, 1, "{}", stderr(&routed));
    assert_eq!(offline.status.code(), Some(2), "{}", stderr(&offline));
    assert!(
        stderr(&offline).contains("error[offline-network-needed]"),
        "{}",
        stderr(&offline)
    );
    assert_eq!(world.spawns(), spawns, "the provider started offline");
    assert_eq!(world.requests().len(), requests);
}

/// Run git with `args` in `dir` of `tree`, with no user or system config and no `GIT_`
/// variable of the test's own environment.
fn git(tree: &Tree, dir: &str, args: &[&str]) {
    let mut command = std::process::Command::new("git");
    support::git::remove_git_variables(&mut command, std::env::vars_os().map(|(name, _)| name));
    let status = command
        .current_dir(tree.path(dir))
        .env("HOME", tree.path("home"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", tree.path("home/gitconfig"))
        .args(args)
        .status_fenced()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

/// The config of `u/` in [`diff_tree`] that names a `[hooks]` route.
const HOOK_CONFIG: &str = "schema_version = 3\n\n[[hooks.scorers]]\nhook = \"acme:quality\"\n";

/// A repository with a committed tree and one change: `c/` lists the data plugin `beta`, and
/// `c/x.md` gains a `betaword` line, line 5. `u/` has the config `u_config`; `u/y.md` is
/// committed unchanged when `with_file`, and `u/` holds only its config otherwise.
fn diff_tree(u_config: &str, with_file: bool) -> Tree {
    let tree = Tree::new();
    tree.write("home/gitconfig", "");
    tree.data_project("repo/c", "beta", "betaword");
    tree.write("repo/c/x.md", "# Title\n\nPlain words here.\n");
    tree.write("repo/u/slopvac.toml", u_config);
    if with_file {
        tree.write("repo/u/y.md", DOC);
    }
    git(&tree, "repo", &["init", "-q"]);
    git(&tree, "repo", &["add", "."]);
    git(
        &tree,
        "repo",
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
    tree.write(
        "repo/c/x.md",
        "# Title\n\nPlain words here.\n\nA betaword line.\n",
    );
    tree
}

/// `slopvac lint --format json --diff-working-tree <targets>` in `repo/` of `tree`: the exit
/// status, the report and standard error.
fn diff_lint(tree: &Tree, targets: &[&str]) -> (Option<i32>, Value, String) {
    let mut command = tree.slopvac("repo");
    support::git::remove_git_variables(&mut command, std::env::vars_os().map(|(name, _)| name));
    let out = command
        .args(["lint", "--format", "json", "--diff-working-tree"])
        .args(targets)
        .output_fenced()
        .unwrap();
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    (
        out.status.code(),
        report,
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// Assert that [`diff_lint`] of `targets` exits 0 with one document, `c/x.md`, whose plugin
/// finding is `beta:c.r0` on line 5, and no notice.
fn assert_diff_lints_only_the_change(tree: &Tree, targets: &[&str]) {
    let (code, report, stderr) = diff_lint(tree, targets);

    assert_eq!(code, Some(0), "{report}\n{stderr}");
    let docs: Vec<&str> = report["documents"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["path"].as_str())
        .collect();
    assert_eq!(docs, ["c/x.md"], "{report}");
    let findings: Vec<(&str, u64)> = report["documents"][0]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| Some((f["rule_id"].as_str()?, f["line"].as_u64()?)))
        .filter(|(rule, _)| !rule.starts_with("core:"))
        .collect();
    assert_eq!(findings, [("beta:c.r0", 5)], "{report}");
    assert_eq!(report["notices"], serde_json::json!([]), "{report}");
}

/// A diff-scoped run reaches the config of a changed input only: `u/`, whose only file is
/// unchanged, names a `[hooks]` route, and `c/x.md`, the changed file, still takes the data
/// plugin of its own config. `u/` adds no notice and no document.
#[test]
fn a_diff_scoped_run_takes_no_config_from_an_unchanged_subtree() {
    let tree = diff_tree(HOOK_CONFIG, true);
    assert_diff_lints_only_the_change(&tree, &["."]);
}

/// Naming a directory does not admit its config under diff scope: `u/` holds only a config
/// that names a `[hooks]` route, and no changed input reaches it, so the run stays a
/// data-plugin run and `c/x.md` takes the plugin of its own config.
#[test]
fn a_diff_scoped_run_takes_no_config_from_a_named_empty_directory() {
    let tree = diff_tree(HOOK_CONFIG, false);
    assert_diff_lints_only_the_change(&tree, &["c/x.md", "u"]);
}

/// The `[[plugins]]` list of a `u/` config in [`diff_tree`]: the plugin `gamma`, which is never
/// installed.
const GAMMA: &str = "\n[[plugins]]\nid = \"gamma\"\nsource = \"plugins/gamma\"\n";

/// A config that the diff scope leaves unreached loads no plugin, but its keys qualified with
/// `core:` are still checked against the core catalogue: `u/` lists `gamma`, and its unknown
/// category `core:nope` stops the run with `config-unknown-category`.
#[test]
fn an_unreached_plugin_config_still_checks_its_core_keys() {
    let qualified = format!("schema_version = 3\n\n[categories]\n\"core:nope\" = \"off\"\n{GAMMA}");
    let tree = diff_tree(&qualified, true);
    let (code, report, stderr) = diff_lint(&tree, &["."]);
    assert_eq!(code, Some(2), "{report}\n{stderr}");
    assert_eq!(report["documents"], serde_json::json!([]), "{report}");
    let codes: Vec<&str> = report["notices"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|n| n["code"].as_str())
        .collect();
    assert_eq!(codes, ["config-unknown-category"], "{report}");
}

/// A bare key of an unreached plugin config may name a category of a plugin that the run does
/// not load, so it is not checked: `u/` lists `gamma` and the bare category `nope`, and the
/// run lints `c/x.md` alone.
#[test]
fn an_unreached_plugin_config_leaves_its_bare_keys_unchecked() {
    let bare = format!("schema_version = 3\n\n[categories]\nnope = \"off\"\n{GAMMA}");
    let tree = diff_tree(&bare, true);
    assert_diff_lints_only_the_change(&tree, &["."]);
}

/// `--disable` and `--category` select across the run's plugin sets: a qualified name that
/// only `a/`'s plugin defines disables that rule in `a/x.md`, and leaves `b/y.md`, whose config
/// lists no plugin, linted. `--category alpha:c` runs that category in `a/x.md` and no category
/// in `b/y.md`. A name that no set defines is still a usage error.
#[test]
fn nightly_a_selector_of_one_plugin_set_leaves_the_inputs_of_another_linted() {
    let tree = Tree::new();
    tree.data_project("a", "alpha", "alphaword");
    tree.write("b/slopvac.toml", "schema_version = 3\n");
    let text = "# Title\n\nWe saw alphaword here. We think it's great.\n";
    tree.write("a/x.md", text);
    tree.write("b/y.md", text);

    let disabled = tree.lint(".", &["--disable", "alpha:c.r0", "a/x.md", "b/y.md"]);
    assert_eq!(disabled.code, Some(0), "{}", disabled.text);
    assert!(disabled.has_doc("b/y.md"), "{}", disabled.report);
    assert_eq!(found(&disabled, "a/x.md"), []);
    let core_a = disabled.findings("a/x.md");
    assert!(
        !core_a.is_empty(),
        "core rules still run: {}",
        disabled.report
    );
    assert_eq!(core_a, disabled.findings("b/y.md"));

    let only = tree.lint(".", &["--category", "alpha:c", "a/x.md", "b/y.md"]);
    assert_eq!(only.code, Some(0), "{}", only.text);
    assert_eq!(only.findings("a/x.md"), [pair("alpha:c.r0", "alpha 1.0.0")]);
    assert_eq!(only.findings("b/y.md"), []);

    let unknown = tree.lint(".", &["--disable", "nosuch:c.r0", "a/x.md", "b/y.md"]);
    assert_selection_unknown(&unknown, "nosuch:c.r0");
}

/// Assert that `run` stopped with the usage error of the unknown selector `name`: exit 2, a
/// report with no document and one `usage` notice whose message names `name`.
fn assert_selection_unknown(run: &Run, name: &str) {
    assert_eq!(run.code, Some(2), "{}", run.text);
    assert_eq!(
        run.report["documents"],
        serde_json::json!([]),
        "{}",
        run.text
    );
    let message = format!("unknown category or rule {name:?}; see `slopvac rules`");
    assert_eq!(
        run.report["notices"],
        serde_json::json!([{"code": "usage", "level": "warning", "message": message}]),
        "{}",
        run.text
    );
}

/// The selector exception for a failed set covers only the plugins of that set: `a/`'s
/// plugin `alpha` loaded and `c/`'s set failed, so `--disable alpha:c.typo` and
/// `--category alpha:typo` are still unknown selectors.
#[test]
fn heavy_a_typo_qualified_with_a_loaded_plugin_is_an_unknown_selector() {
    let tree = Tree::new();
    tree.data_project("a", "alpha", "alphaword");
    tree.project(
        "c",
        "",
        &["beta"],
        &[Plugin::new("beta", "betaword")],
        false,
    );
    for dir in ["a", "c"] {
        tree.write(&format!("{dir}/x.md"), DOC);
    }

    for flag in [["--disable", "alpha:c.typo"], ["--category", "alpha:typo"]] {
        let run = tree.lint(".", &[flag[0], flag[1], "a/x.md", "c/x.md"]);
        assert_selection_unknown(&run, flag[1]);
    }
}

/// A selector of a plugin whose set failed to load is not unknown: `b/`'s plugin `beta` is
/// not trusted, so `--disable beta:c.r0` leaves `a/x.md` linted with its own plugin's finding,
/// and `b/y.md` is refused with `plugin-untrusted` rather than the run with a usage error.
#[test]
fn a_selector_of_a_failed_set_leaves_the_other_inputs_linted() {
    let tree = Tree::new();
    tree.data_project("a", "alpha", "alphaword");
    tree.project(
        "b",
        "",
        &["beta"],
        &[Plugin::new("beta", "betaword")],
        false,
    );
    tree.write("a/x.md", DOC);
    tree.write("b/y.md", DOC);

    let run = tree.lint(".", &["--disable", "beta:c.r0", "a/x.md", "b/y.md"]);

    assert_eq!(run.code, Some(2), "{}", run.text);
    assert_eq!(found(&run, "a/x.md"), [pair("alpha:c.r0", "alpha 1.0.0")]);
    assert!(!run.has_doc("b/y.md"), "{}", run.report);
    assert_eq!(run.codes(), ["plugin-untrusted"], "{}", run.report);
}

/// A config whose `[[plugins]]` list `p0` to `p{n-1}`, none of them locked or installed, with
/// `hooks`, the text of its `[hooks]` table.
fn routed_config(n: usize, hooks: &str) -> String {
    use std::fmt::Write as _;
    let mut text = String::from("schema_version = 3\n");
    for i in 0..n {
        write!(
            text,
            "[[plugins]]\nid = \"p{i}\"\nsource = \"plugins/p{i}\"\n"
        )
        .unwrap();
    }
    text.push_str("[hooks]\n");
    text.push_str(hooks);
    text
}

/// The taggers `p0:t` to `p{n-1}:t`, as a `[hooks]` line.
fn tagger_routes(n: usize) -> String {
    let list: Vec<String> = (0..n).map(|i| format!("\"p{i}:t\"")).collect();
    format!("taggers = [{}]\n", list.join(", "))
}

/// The `data` of the `config-budget-exceeded` notices of `run`.
fn host_budget_data(run: &Run) -> Vec<Value> {
    run.report["notices"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|n| n["code"] == "config-budget-exceeded")
        .map(|n| n["data"].clone())
        .collect()
}

/// A config that routes the `lint` hooks of 9 code plugins stops the run at the limit of 8, with
/// `{budget, limit, path}`, before any plugin is read: none of them is locked or installed, and
/// the run names the limit rather than the missing lock. At 8 the limit passes, and the run
/// stops at the lock instead.
#[rstest::rstest]
#[case::past_the_limit(9, true)]
#[case::at_the_limit(8, false)]
fn the_plugin_hosts_limit_is_checked_before_any_plugin_is_read(
    #[case] plugins: usize,
    #[case] refused: bool,
) {
    let tree = Tree::new();
    tree.write(
        "slopvac.toml",
        &routed_config(plugins, &tagger_routes(plugins)),
    );
    tree.write("a.md", DOC);

    let run = tree.lint(".", &["a.md"]);

    assert_eq!(run.code, Some(2), "{}", run.text);
    // The report carries the refusal in its verdict, whatever the level of its notice.
    assert_eq!(run.report["summary"]["passed"], false, "{}", run.report);
    let data = host_budget_data(&run);
    if refused {
        assert_eq!(
            data,
            [serde_json::json!({"budget": "plugin-hosts", "limit": 8, "path": "slopvac.toml"})],
            "{}",
            run.report
        );
    } else {
        assert_eq!(data, Vec::<Value>::new(), "{}", run.report);
    }
}

/// What does not count toward the limit: a plugin that several routes reach counts once, a
/// plugin that only the selected reporter reaches starts at delivery, and a command that calls
/// no hook, such as `rules`, starts none. Each run passes the limit and stops at the next check,
/// the lock that none of the plugins has.
#[rstest::rstest]
#[case::one_plugin_two_routes(
    8,
    format!("{}scorers = [{{ hook = \"p0:s\" }}]\n", tagger_routes(8)),
    &["lint", "--format", "json", "a.md"][..]
)]
#[case::reporter_only(
    9,
    format!("{}reporters = [\"p8:html\"]\n", tagger_routes(8)),
    &["lint", "--format", "plugin:p8:html", "a.md"][..]
)]
#[case::rules(9, tagger_routes(9), &["rules", "--format", "json"][..])]
fn routes_that_start_no_extra_host_pass_the_plugin_hosts_limit(
    #[case] plugins: usize,
    #[case] hooks: String,
    #[case] args: &[&str],
) {
    let tree = Tree::new();
    tree.write("slopvac.toml", &routed_config(plugins, &hooks));
    tree.write("a.md", DOC);

    let run = tree.run(".", args);

    assert_eq!(run.code, Some(2), "{}", run.text);
    assert_eq!(run_codes(&run), ["plugin-not-locked"], "{}", run.text);
}

/// `lint --explain-config` reads a binary input through the extractor that `[formats]` maps it
/// to, which starts that plugin, so it checks the limit as `lint` does: 9 routed code plugins
/// make the inputs of their config incomplete before any plugin is read.
#[test]
fn explain_config_checks_the_plugin_hosts_limit_for_a_mapped_binary_input() {
    let tree = Tree::new();
    let config = routed_config(9, &tagger_routes(9)) + "\n[formats]\ndocx = \"p0:office\"\n";
    tree.write("slopvac.toml", &config);
    tree.write("a.docx", "PK not a real archive");

    let run = tree.run(
        ".",
        &["lint", "--explain-config", "--format", "json", "a.docx"],
    );

    // The limit makes the inputs of that config incomplete: none is explained.
    assert_eq!(run.code, Some(2), "{}", run.text);
    assert_eq!(
        run.report["inputs"],
        serde_json::json!([]),
        "{}",
        run.report
    );
    assert_eq!(
        run_codes(&run),
        ["config-budget-exceeded"],
        "{}",
        run.stderr
    );
}

/// The route preflight of `slopvac doctor` checks the plugin-hosts limit as `lint` does: past
/// it, each route that `lint` calls is `refused` with `config-budget-exceeded`. The limit counts
/// plugins, not routes: at the limit, 8 plugins with 9 routes stay `not-installed`, since none
/// of the plugins is locked.
#[rstest::rstest]
#[case::past_the_limit(9, None, "refused", Some("config-budget-exceeded"))]
#[case::at_the_limit(8, Some("p0:u"), "not-installed", None)]
fn doctor_checks_the_plugin_hosts_limit_as_lint_does(
    #[case] plugins: usize,
    #[case] second_hook: Option<&str>,
    #[case] status: &str,
    #[case] code: Option<&str>,
) {
    let hooks: Vec<String> = (0..plugins)
        .map(|i| format!("p{i}:t"))
        .chain(second_hook.map(str::to_owned))
        .collect();
    let tree = Tree::new();
    tree.write(
        "slopvac.toml",
        &routed_config(
            plugins,
            &format!("taggers = {}\n", serde_json::json!(hooks)),
        ),
    );

    let run = tree.run(".", &["doctor", "--format", "json"]);

    assert_eq!(run.code, Some(2), "{}", run.text);
    assert_eq!(run.report["ok"], false, "{}", run.report);
    let expected: Vec<Value> = hooks
        .iter()
        .map(|hook| {
            serde_json::json!({"kind": "tagger", "hook": hook, "status": status, "code": code})
        })
        .collect();
    assert_eq!(
        run.report["routes"],
        Value::from(expected),
        "{}",
        run.report
    );
}

/// The codes of `run`: the notices of its report, or else the code of each `error[<code>]` line
/// on standard error, which a run without a JSON report writes.
fn run_codes(run: &Run) -> Vec<String> {
    let codes = run.codes();
    if !codes.is_empty() {
        return codes;
    }
    run.stderr
        .lines()
        .filter_map(|l| l.strip_prefix("error[")?.split_once(']'))
        .map(|(code, _)| code.to_owned())
        .collect()
}
