//! Hook wiring S6: the plan display, `--diff`, `--apply`, `--check` and `--remove` of a plugin
//! recipe, ownership per plugin and harness, and the setup lifecycle end to end (design r3,
//! sections 6.4 and 6.5).
//!
//! The display tests assert on the JSON of `--format json`. The text report is checked only for
//! the escaping that the contract names (`slopvac_sanitize::line` and `terminal`).
#![cfg(unix)]

use crate::hooks_s6;

use hooks_s6::{Plugin, World, block, config, file, merge, remove, write};
use serde_json::json;

/// `acme` with the recipe `kit` for the harness `zed`, allowed.
fn acme() -> World {
    World::new(
        &[Plugin::new("acme").recipe("kit", &["zed"])],
        &config(&["acme"], &["acme:kit"], ""),
    )
}

/// `acme` with two recipes, `kit` for `zed` and `vim` for `vim`, both allowed.
fn acme_two_harnesses() -> World {
    World::new(
        &[Plugin::new("acme")
            .recipe("kit", &["zed"])
            .recipe("vim", &["vim"])],
        &config(&["acme"], &["acme:kit", "acme:vim"], ""),
    )
}

/// "**Display.** One line per file: action, path escaped with `slopvac_sanitize::line`"
///
/// The JSON report names each path as the plan wrote it. The text report shows it escaped.
#[test]
fn the_plan_shows_one_file_per_entry_with_the_path_escaped() {
    let w = acme();
    let tricky = "docs/a\u{202e}dm.txt";
    w.plan(
        "acme",
        "kit",
        &[write("docs/plain.md", "a\n"), write(tricky, "b\n")],
    );
    let doc = w.setup(&["acme:zed", "--format", "json"]);
    doc.assert_ok();
    let doc = doc.json();
    assert_eq!(doc["files"].as_array().unwrap().len(), 2, "{doc}");
    file(&doc, "docs/plain.md");
    file(&doc, tricky);
    let text = w.setup(&["acme:zed"]);
    text.assert_ok();
    assert!(text.stdout.contains(&slopvac_sanitize::line(tricky)));
    assert!(!text.stdout.contains('\u{202e}'), "{:?}", text.stdout);
    assert!(!w.exists("docs"));
}

/// "**Display.** One line per file: action, path ..., byte count, and a mark for each path that
/// needs `--allow-path`."
///
/// One plan carries every field. The content is multibyte, so a character count fails where the
/// byte count passes.
#[test]
fn the_plan_shows_the_action_the_byte_count_and_the_allow_mark_of_each_file() {
    let w = acme();
    let (marked, plain) = (".vscode/a.json", "docs/b.md");
    w.plan(
        "acme",
        "kit",
        &[
            write(marked, "{\"é\": 1}\n"),
            merge(plain, &block("é")),
            remove("docs/gone.md"),
        ],
    );
    let run = w.setup(&["acme:zed", "--allow-path", marked, "--format", "json"]);
    run.assert_ok();
    let doc = run.json();
    assert_eq!(doc["mode"], "plan");
    let (a, b) = (file(&doc, marked), file(&doc, plain));
    assert_eq!(a["bytes"], "{\"é\": 1}\n".len());
    assert_ne!(a["bytes"], "{\"é\": 1}\n".chars().count());
    assert_eq!(b["bytes"], block("é").len());
    assert_eq!(
        (a["action"].as_str(), b["action"].as_str()),
        (Some("write"), Some("merge"))
    );
    assert_eq!(file(&doc, "docs/gone.md")["action"], "remove");
    assert_eq!(
        (&a["needs_allow_path"], &b["needs_allow_path"]),
        (&json!(true), &json!(false))
    );
    assert!([a, b].iter().all(|f| f["state"] == "planned"), "{doc}");
}

/// "**Display.** One line per file: action, path ..., byte count, and a mark" (absence:
/// without `--diff` the content is not reported).
#[test]
fn the_plan_without_diff_reports_no_content() {
    let w = acme();
    w.plan("acme", "kit", &[write("docs/a.md", "content-token-7f3a\n")]);
    let run = w.setup(&["acme:zed", "--format", "json"]);
    run.assert_ok();
    assert!(file(&run.json(), "docs/a.md").get("diff").is_none());
    assert!(!run.stdout.contains("content-token-7f3a"), "{}", run.stdout);
    let text = w.setup(&["acme:zed"]);
    assert!(
        !text.stdout.contains("content-token-7f3a"),
        "{}",
        text.stdout
    );
}

/// "`--diff` prints content through `slopvac_sanitize::terminal`."
#[test]
fn diff_prints_the_content_through_the_terminal_escape() {
    let w = acme();
    let content = "plain-line-91c2\nred \u{1b}[31mtext\n::warning::forged\n##[group]forged\n";
    w.plan("acme", "kit", &[write("docs/a.md", content)]);
    let before = w.tree();
    let run = w.setup(&["acme:zed", "--diff"]);
    run.assert_ok();
    for line in slopvac_sanitize::terminal(content).lines() {
        assert!(
            run.stdout.contains(line),
            "missing {line:?}\n{}",
            run.stdout
        );
    }
    assert!(!run.stdout.contains('\u{1b}'), "{:?}", run.stdout);
    assert!(
        !run.stdout.lines().any(|l| l.trim_start().starts_with("::")),
        "{}",
        run.stdout
    );
    assert!(!run.stdout.contains("##["), "{}", run.stdout);
    assert_eq!(w.tree(), before, "--diff wrote");
    let doc = w.setup(&["acme:zed", "--diff", "--format", "json"]).json();
    assert_eq!(
        file(&doc, "docs/a.md")["diff"],
        json!(slopvac_sanitize::terminal(content))
    );
}

/// The plugin's shutdown is part of the plan: at `shutdown` it sends `noise` unsolicited
/// messages. 1,000 is its cap, so the plan applies; 1,001 crosses the cap during the final drain
/// only, so `--apply` refuses with the protocol violation and writes nothing (threat model P3).
#[rstest::rstest]
#[case::at_the_cap(1000, None)]
#[case::past_the_cap(1001, Some("plugin-protocol-violation"))]
fn a_cap_crossed_by_the_final_drain_refuses_the_plan(
    #[case] noise: usize,
    #[case] refused: Option<&str>,
) {
    let w = acme();
    w.plan("acme", "kit", &[write("docs/plain.md", "a\n")]);
    w.shutdown_noise("acme", noise);

    let run = w.setup(&["acme:zed", "--apply"]);

    assert_eq!(w.spawns("acme"), 1, "{}", run.stderr);
    match refused {
        Some(code) => {
            assert_eq!(run.code, Some(2), "{}", run.stderr);
            assert_eq!(run.codes, [code], "{}", run.stderr);
            assert!(!w.exists("docs"));
        }
        None => {
            run.assert_ok();
            assert_eq!(w.read("docs/plain.md"), "a\n");
        }
    }
}

/// "A `write` to an existing file is refused with `recipe-target-exists`, unless a `done`
/// journal entry of the same plugin and harness owns it." (another harness of the same plugin
/// owns it)
#[test]
fn a_write_to_a_file_another_harness_owns_is_refused_with_recipe_target_exists() {
    let w = acme_two_harnesses();
    w.plan("acme", "kit", &[write("shared.md", "zed\n")]);
    w.plan("acme", "vim", &[write("shared.md", "vim\n")]);
    w.setup(&["acme:zed", "--apply"]).assert_ok();
    w.setup(&["acme:vim", "--apply"])
        .assert_refused("recipe-target-exists");
    assert_eq!(w.read("shared.md"), "zed\n");
}

/// "A `write` to an existing file is refused with `recipe-target-exists`, unless a `done`
/// journal entry of the same plugin and harness owns it." (another plugin owns it)
#[test]
fn a_write_to_a_file_another_plugin_owns_is_refused_with_recipe_target_exists() {
    let w = World::new(
        &[
            Plugin::new("acme").recipe("kit", &["zed"]),
            Plugin::new("beta").recipe("kit", &["zed"]),
        ],
        &config(&["acme", "beta"], &["acme:kit", "beta:kit"], ""),
    );
    w.plan("acme", "kit", &[write("shared.md", "acme\n")]);
    w.plan("beta", "kit", &[write("shared.md", "beta\n")]);
    w.setup(&["acme:zed", "--apply"]).assert_ok();
    w.setup(&["beta:zed", "--apply"])
        .assert_refused("recipe-target-exists");
    assert_eq!(w.read("shared.md"), "acme\n");
}

/// "`remove` in a plan deletes a file or block that a `done` entry of the same plugin and
/// harness owns. Anything else is `recipe-remove-unowned`."
#[test]
fn a_plan_remove_of_a_file_another_harness_owns_is_refused_with_recipe_remove_unowned() {
    let w = acme_two_harnesses();
    w.plan("acme", "kit", &[write("shared.md", "zed\n")]);
    w.plan("acme", "vim", &[remove("shared.md")]);
    w.setup(&["acme:zed", "--apply"]).assert_ok();
    w.setup(&["acme:vim", "--apply"])
        .assert_refused("recipe-remove-unowned");
    assert_eq!(w.read("shared.md"), "zed\n");
}

/// "`slopvac setup acme:zed --remove` ... handles each `done` entry of that plugin and
/// harness."
#[test]
fn remove_handles_only_the_entries_of_its_plugin_and_harness() {
    let w = acme_two_harnesses();
    w.plan("acme", "kit", &[write("zed.md", "zed\n")]);
    w.plan("acme", "vim", &[write("vim.md", "vim\n")]);
    w.setup(&["acme:zed", "--apply"]).assert_ok();
    w.setup(&["acme:vim", "--apply"]).assert_ok();
    w.setup(&["acme:vim", "--remove"]).assert_ok();
    assert!(!w.exists("vim.md"));
    assert_eq!(w.read("zed.md"), "zed\n");
    assert_eq!(
        w.journal(),
        vec![("acme".into(), "zed".into(), "zed.md".into(), "done".into())]
    );
}

/// The design's e2e case: "plan only, `--apply`, `--check` before and after an edit,
/// `--remove`, and `--remove` after a user edit", over "**Write gate.** The host writes a
/// plugin plan only under `--apply`", "**`--check`.** ... Drift exits 1." and "A file whose
/// identity no longer matches stays, keeps its entry, and is reported as
/// `recipe-remove-changed`. Otherwise the host deletes the created file or removes the merged
/// block".
#[test]
fn the_setup_lifecycle_runs_plan_apply_check_edit_and_remove() {
    let w = acme();
    w.put("NOTES.md", "user text\n");
    w.plan(
        "acme",
        "kit",
        &[
            write(".zed/one.md", "one\n"),
            write(".zed/two.md", "two\n"),
            merge("NOTES.md", &block("steer")),
        ],
    );
    let start = w.tree();

    w.setup(&["acme:zed"]).assert_ok();
    assert_eq!(w.tree(), start, "a plan without --apply wrote");

    w.setup(&["acme:zed", "--apply"]).assert_ok();
    assert_eq!(w.read(".zed/one.md"), "one\n");
    assert!(w.read("NOTES.md").contains(&block("steer")));
    assert!(w.read("NOTES.md").contains("user text\n"));

    let check = w.setup(&["acme:zed", "--check"]);
    assert_eq!(check.code, Some(0), "{}", check.stderr);

    w.put(".zed/two.md", "edited by the user\n");
    let drift = w.setup(&["acme:zed", "--check"]);
    assert_eq!(drift.code, Some(1), "{}", drift.stderr);

    w.setup(&["acme:zed", "--remove"])
        .assert_refused("recipe-remove-changed");
    assert!(!w.exists(".zed/one.md"));
    assert_eq!(w.read(".zed/two.md"), "edited by the user\n");
    assert_eq!(w.read("NOTES.md"), "user text\n");
    let left: Vec<String> = w.journal().into_iter().map(|(_, _, p, _)| p).collect();
    assert_eq!(left, vec![".zed/two.md".to_owned()]);
}

/// "`--format json` prints the setup document" (boundary: a built-in harness prints the same
/// document as a plugin recipe: the install, the check and the removal, each with its mode, the
/// state of every file and the exit code)
#[test]
fn a_built_in_harness_prints_the_setup_document_for_install_check_and_remove() {
    let w = World::new(&[], &config(&[], &[], ""));
    let states = |doc: &serde_json::Value| -> Vec<String> {
        doc["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["state"].as_str().unwrap().to_owned())
            .collect()
    };

    let run = w.setup(&["claude", "--format", "json"]);
    run.assert_ok();
    let doc = run.json();
    assert_eq!(
        (doc["mode"].as_str(), doc["exit"].as_u64()),
        (Some("apply"), Some(0))
    );
    let steering = doc["files"][0]["path"].as_str().unwrap().to_owned();
    assert_eq!(doc["files"][0]["state"], "committed", "{doc}");
    assert!(w.exists(&steering));
    assert!(
        states(&doc)
            .iter()
            .all(|s| s == "committed" || s == "unchanged")
    );

    let again = w.setup(&["claude", "--format", "json"]).json();
    assert!(states(&again).iter().all(|s| s == "unchanged"), "{again}");

    let check = w.setup(&["claude", "--check", "--format", "json"]);
    check.assert_ok();
    let doc = check.json();
    assert_eq!(doc["mode"], "check");
    assert!(
        states(&doc)
            .iter()
            .all(|s| s == "current" || s == "disabled"),
        "{doc}"
    );

    let removed = w.setup(&["claude", "--remove", "--format", "json"]);
    removed.assert_ok();
    let doc = removed.json();
    assert_eq!(doc["mode"], "remove");
    assert_eq!(doc["files"][0]["state"], "removed", "{doc}");

    // Drift is exit 1 in the document and in the process.
    let drift = w.setup(&["claude", "--check", "--format", "json"]);
    assert_eq!(drift.code, Some(1), "{}", drift.stderr);
    assert_eq!(drift.json()["exit"], 1);
}

/// "A built-in harness prints the setup document" (`pi` shares `AGENTS.md` and `.agents/skills`
/// with `agents`; remove restores an `AGENTS.md` that existed before)
#[test]
fn pi_installs_checks_and_removes_through_the_cli_and_restores_agents_md() {
    let w = World::new(&[], &config(&[], &[], ""));
    w.put("AGENTS.md", "# Mine\n\nKeep this.\n");
    let skill = ".agents/skills/slopvac-prose/SKILL.md";
    let rows = |doc: &serde_json::Value| -> Vec<(String, String, String)> {
        doc["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| {
                (
                    f["path"].as_str().unwrap().to_owned(),
                    f["action"].as_str().unwrap().to_owned(),
                    f["state"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    };
    let row = |p: &str, a: &str, s: &str| (p.to_owned(), a.to_owned(), s.to_owned());

    let run = w.setup(&["pi", "--format", "json"]);
    run.assert_ok();
    let doc = run.json();
    assert_eq!(
        (doc["mode"].as_str(), doc["exit"].as_u64()),
        (Some("apply"), Some(0))
    );
    assert_eq!(
        rows(&doc),
        [
            row("./AGENTS.md", "merge", "committed"),
            row(&format!("./{skill}"), "write", "committed"),
        ]
    );
    assert!(w.read("AGENTS.md").starts_with("# Mine\n\nKeep this.\n"));
    assert!(w.exists(skill));

    // The shared files are the `agents` harness's files: it sees them as current.
    let agents = w.setup(&["agents", "--check", "--format", "json"]);
    agents.assert_ok();
    assert_eq!(agents.json()["mode"], "check");

    let check = w.setup(&["pi", "--check", "--format", "json"]);
    check.assert_ok();
    assert_eq!(
        rows(&check.json()),
        [
            row("./AGENTS.md", "merge", "current"),
            row(&format!("./{skill}"), "write", "current"),
        ]
    );

    let removed = w.setup(&["pi", "--remove", "--format", "json"]);
    removed.assert_ok();
    let doc = removed.json();
    assert_eq!(
        (doc["mode"].as_str(), doc["exit"].as_u64()),
        (Some("remove"), Some(0))
    );
    assert!(!w.exists(skill));
    assert_eq!(w.read("AGENTS.md"), "# Mine\n\nKeep this.\n");

    let drift = w.setup(&["pi", "--check", "--format", "json"]);
    assert_eq!(drift.code, Some(1), "{}", drift.stderr);
    assert_eq!(drift.json()["exit"], 1);
}

/// "`--format json` prints the setup document" (boundary: an apply that deletes a managed file
/// reports the deletion, not a write)
#[test]
fn a_built_in_apply_that_deletes_the_skill_reports_remove_and_removed() {
    let w = World::new(&[], &config(&[], &[], ""));
    w.setup(&["claude"]).assert_ok();
    let skill = "./.claude/skills/slopvac-prose/SKILL.md";
    assert!(w.exists(skill));
    let run = w.setup(&["claude", "--no-skill", "--format", "json"]);
    run.assert_ok();
    let doc = run.json();
    assert!(!w.exists(skill), "{doc}");
    let row = file(&doc, skill);
    assert_eq!(
        (row["action"].as_str(), row["state"].as_str()),
        (Some("remove"), Some("removed")),
        "{doc}"
    );
}

/// "`--format json` prints the setup document" (boundary: removing a harness with its own steering file keeps the skill
/// that another still uses, and the document is the `builtin-remove` corpus example)
#[test]
fn removing_one_harness_keeps_the_skill_that_another_shares() {
    let w = World::new(&[], &config(&[], &[], ""));
    // A non-empty override gives codex its own steering file, apart from the one opencode reads.
    w.put("AGENTS.override.md", "local override\n");
    w.setup(&["codex"]).assert_ok();
    w.setup(&["opencode"]).assert_ok();
    let run = w.setup(&["codex", "--remove", "--format", "json"]);
    run.assert_ok();
    let doc = run.json();
    let shared = "./.agents/skills/slopvac-prose/SKILL.md";
    assert!(w.exists(shared), "{doc}");
    assert_eq!(file(&doc, shared)["state"], "kept", "{doc}");
    let example = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../schemas/v3/conformance/setup-output/valid/builtin-remove.json");
    let example: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(example).unwrap()).unwrap();
    assert_eq!(doc, example);
}

/// A notice goes to standard error and leaves standard output as the one JSON document.
#[test]
fn a_built_in_notice_goes_to_stderr_and_stdout_stays_one_document() {
    let w = World::new(&[], &config(&[], &[], ""));
    let run = w.setup(&["claude", "--agent", "--format", "json"]);
    run.assert_ok();
    assert_eq!(run.json()["mode"], "apply");
    assert!(
        run.stderr.contains("setup-reviewer-model-unset"),
        "{}",
        run.stderr
    );
    assert!(
        !run.stdout.contains("setup-reviewer-model-unset"),
        "{}",
        run.stdout
    );
}
