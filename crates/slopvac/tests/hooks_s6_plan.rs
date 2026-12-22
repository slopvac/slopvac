//! Hook wiring S6: the plan display, `--diff`, `--apply`, `--check` and `--remove` of a plugin
//! recipe, ownership per plugin and harness, and the setup lifecycle end to end (design r3,
//! sections 6.4 and 6.5).
//!
//! Setup prints no JSON. The display tests compare stdout with the output of
//! `slopvac_sanitize::line` and `slopvac_sanitize::terminal`, which the contract names, and
//! compare two plan lines with each other; they never match fixed wording.
#![cfg(unix)]
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

mod hooks_s6;

use hooks_s6::{Plugin, Run, World, block, config, merge, remove, write};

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

/// The one stdout line that shows `path`, with the escaped path replaced by `<path>`.
#[track_caller]
fn plan_line(run: &Run, path: &str) -> String {
    let shown = slopvac_sanitize::line(path);
    let lines = run.lines_with(&shown);
    assert_eq!(lines.len(), 1, "want one line for {shown}\n{}", run.stdout);
    lines[0].replace(&shown, "<path>")
}

/// "**Display.** One line per file: action, path escaped with `slopvac_sanitize::line`"
#[test]
fn the_plan_shows_one_line_per_file_with_the_path_escaped() {
    let w = acme();
    let tricky = "docs/a\u{202e}dm.txt";
    w.plan(
        "acme",
        "kit",
        &[write("docs/plain.md", "a\n"), write(tricky, "b\n")],
    );
    let run = w.setup(&["acme:zed"]);
    run.assert_ok();
    plan_line(&run, "docs/plain.md");
    plan_line(&run, tricky);
    assert!(!run.stdout.contains('\u{202e}'), "{:?}", run.stdout);
    assert!(!w.exists("docs"));
}

/// "**Display.** One line per file: action, path ..., byte count"
#[test]
fn the_plan_line_shows_the_byte_count_of_the_content() {
    let w = acme();
    let content = "x".repeat(4321);
    w.plan("acme", "kit", &[write("docs/big.md", &content)]);
    let run = w.setup(&["acme:zed"]);
    run.assert_ok();
    let line = plan_line(&run, "docs/big.md");
    let numbers: Vec<&str> = line
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .collect();
    assert!(numbers.contains(&"4321"), "{line}");
}

/// "**Display.** One line per file: action, path" (the action is shown: a `write` and a
/// `merge` of the same size get different lines)
#[test]
fn the_plan_line_shows_the_action() {
    let w = acme();
    w.plan(
        "acme",
        "kit",
        &[
            write("docs/a.md", &block("x")),
            merge("docs/b.md", &block("x")),
        ],
    );
    let run = w.setup(&["acme:zed"]);
    run.assert_ok();
    assert_ne!(plan_line(&run, "docs/a.md"), plan_line(&run, "docs/b.md"));
}

/// "**Display.** ... and a mark for each path that needs `--allow-path`."
///
/// Two paths of equal length and content: the one on an `--allow-path` row gets a line that
/// differs from the other, and two plain paths get the same line.
#[test]
fn the_plan_line_marks_a_path_that_needs_allow_path() {
    let w = acme();
    let (marked, plain, plain2) = (".vscode/a.json", "docsxyz/a.json", "docsabc/a.json");
    w.plan(
        "acme",
        "kit",
        &[
            write(marked, "{}\n"),
            write(plain, "{}\n"),
            write(plain2, "{}\n"),
        ],
    );
    let run = w.setup(&["acme:zed", "--allow-path", marked]);
    run.assert_ok();
    assert_eq!(plan_line(&run, plain), plan_line(&run, plain2));
    assert_ne!(plan_line(&run, marked), plan_line(&run, plain));
}

/// "**Display.** One line per file: action, path ..., byte count, and a mark" (absence:
/// without `--diff` the content is not printed).
#[test]
fn the_plan_without_diff_prints_no_content() {
    let w = acme();
    w.plan("acme", "kit", &[write("docs/a.md", "content-token-7f3a\n")]);
    let run = w.setup(&["acme:zed"]);
    run.assert_ok();
    assert!(!run.stdout.contains("content-token-7f3a"), "{}", run.stdout);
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
