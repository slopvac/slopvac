//! Hook wiring S4, the fixer: enabling it, the refusals before it starts, the absence cases and
//! the one-snapshot rule. Written from `hook-wiring-design-r3.md` section 4 and its proposed
//! contract text alone.
//!
//! Each test drives the installed binary with a trusted fixture plugin
//! (`fixtures/hooks/s4/fixer_plugin.py`), and asserts on the bytes left on disk, the JSON report
//! or the plugin's own request log.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

mod hooks_s4;

use hooks_s4::{EVALUATIVE, INFLATION, Plugin, World, acme, fixer_entry, replace_robust};
use serde_json::json;

/// A document with one `robust`, which two rules flag.
const DOC: &str = "# T\n\nIt is robust.\n";
/// `DOC` after the fixer replaced the word.
const FIXED: &str = "# T\n\nIt is acmefixed.\n";

/// > `[[hooks.fixers]]` entries take `hook` and `rules`, a list of rule ids or `<plugin>:*`
/// > patterns. The list is the fixer allowlist. `lint --fix` runs them.
///
/// > The committed bytes are linted again (`file.rs:288`).
#[test]
fn lint_fix_runs_a_listed_fixer_and_the_relint_no_longer_flags_the_word() {
    let world = acme(&[EVALUATIVE, INFLATION], "");
    world.write("a.md", DOC);
    world.script("acme", &replace_robust());
    let run = world.fix("a.md", &[]);
    assert_eq!(world.text("a.md"), FIXED, "{}", run.stderr());
    assert_eq!(world.fix_requests("acme").len(), 1);
    assert_eq!(world.fix_requests("acme")[0]["fixer"], "fix");
    assert!(!run.has_rule(EVALUATIVE), "{}", run.report());
    assert_eq!(run.code(), Some(0), "{}", run.stderr());
}

/// > `lint --fix` runs them.
///
/// Absence case: without `--fix`, no fixer starts and nothing is written.
#[test]
fn lint_without_fix_never_starts_the_fixer() {
    let world = acme(&[EVALUATIVE], "");
    world.write("a.md", DOC);
    world.script("acme", &replace_robust());
    let run = world.run(&["lint", "--format", "json", "a.md"]);
    assert_eq!(run.code(), Some(1), "{}", run.stderr());
    assert_eq!(world.spawns("acme"), 0);
    assert_eq!(world.text("a.md"), DOC);
}

/// > A listed plugin whose hook is not named in `[hooks]` changes nothing.
///
/// (Shared routing rule: a route is one hook that an allowlist names.)
#[test]
fn a_listed_plugin_with_no_fixers_entry_never_starts_and_changes_nothing() {
    let world = World::new(&[Plugin::fixers("acme", &["fix"])], "");
    world.trust();
    world.write("a.md", DOC);
    world.script("acme", &replace_robust());
    let run = world.fix("a.md", &[]);
    assert_eq!(run.code(), Some(1), "{}", run.stderr());
    assert_eq!(world.spawns("acme"), 0);
    assert_eq!(world.text("a.md"), DOC);
}

/// > A code plugin's process starts only for a hook that one of three allowlists names. ... Its
/// > trust hash must be authorized by `plugins trust` or `SLOPVAC_TRUST`, and not revoked. A
/// > failure exits 2 before any spawn.
#[test]
fn an_untrusted_fixer_plugin_exits_2_before_any_spawn_and_writes_nothing() {
    let world = World::new(
        &[Plugin::fixers("acme", &["fix"])],
        &fixer_entry("acme:fix", &[EVALUATIVE]),
    );
    world.write("a.md", DOC);
    world.script("acme", &replace_robust());
    let run = world.fix("a.md", &[]);
    assert_eq!(run.code(), Some(2), "{}", run.stderr());
    assert!(run.reports_code("plugin-untrusted"), "{}", run.stderr());
    assert_eq!(world.spawns("acme"), 0);
    assert_eq!(world.text("a.md"), DOC);
}

/// > The hook must be listed, installed, declared with that kind and claim in the manifest ...
/// > A failure exits 2 before any spawn.
///
/// A `[[hooks.fixers]]` entry for a hook the manifest does not declare.
#[test]
fn a_fixer_entry_for_an_undeclared_hook_is_config_hook_unclaimed() {
    let world = World::new(
        &[Plugin::fixers("acme", &["fix"])],
        &fixer_entry("acme:nope", &[EVALUATIVE]),
    );
    world.trust();
    world.write("a.md", DOC);
    let run = world.fix("a.md", &[]);
    assert_eq!(run.code(), Some(2), "{}", run.stderr());
    assert!(
        run.reports_code("config-hook-unclaimed"),
        "{}",
        run.stderr()
    );
    assert_eq!(world.spawns("acme"), 0);
    assert_eq!(world.text("a.md"), DOC);
}

/// > The hook must be ... declared with that kind ... in the manifest.
///
/// A `[[hooks.fixers]]` entry that names a hook of another kind.
#[test]
fn a_fixer_entry_for_a_hook_of_another_kind_is_config_hook_unclaimed() {
    let plugin = Plugin {
        id: "acme",
        hooks: vec![("tagger", "fix")],
    };
    let world = World::new(&[plugin], &fixer_entry("acme:fix", &[EVALUATIVE]));
    world.trust();
    world.write("a.md", DOC);
    let run = world.fix("a.md", &[]);
    assert_eq!(run.code(), Some(2), "{}", run.stderr());
    assert!(
        run.reports_code("config-hook-unclaimed"),
        "{}",
        run.stderr()
    );
    assert_eq!(world.text("a.md"), DOC);
}

/// > After the snapshot lint, the callback receives the snapshot's `Input` and `Document` and
/// > returns plugin edits. All selection, validation and merging happen against that snapshot.
///
/// The request holds the text the host read, and each finding's span indexes that text.
#[test]
fn the_fixer_request_holds_the_snapshot_text_and_findings_that_index_it() {
    let world = acme(&[EVALUATIVE], "");
    world.write("a.md", DOC);
    world.script("acme", &replace_robust());
    world.fix("a.md", &[]);
    let requests = world.fix_requests("acme");
    assert_eq!(requests.len(), 1);
    let docs = requests[0]["documents"].as_array().unwrap();
    assert_eq!(docs.len(), 1);
    assert_eq!(docs[0]["text"], DOC);
    assert_eq!(
        world.sent_findings("acme"),
        vec![(EVALUATIVE.to_owned(), "robust".to_owned())]
    );
}

/// > The commit passes `source.as_bytes()` as the expected original, as `fix_file_in` does at
/// > `9966e90a`, so a file changed since the read is `Refusal::Changed`.
///
/// The plugin rewrites the file while it answers. The host keeps the other writer's bytes and
/// reports `fix-changed`.
#[test]
fn a_file_changed_after_the_read_is_refused_and_keeps_the_other_writers_bytes() {
    let world = acme(&[EVALUATIVE], "");
    world.write("a.md", DOC);
    let other = "# T\n\nIt is robust.\n\nAnother writer was here.\n";
    let path = world.project().join("a.md");
    world.script(
        "acme",
        &json!({ "fix": {
            "edits": [{ "find": "robust", "with": "acmefixed" }],
            "mutate": { "path": path, "text": other },
        } }),
    );
    let run = world.fix("a.md", &[]);
    assert_eq!(run.code(), Some(2), "{}", run.stderr());
    assert!(run.reports_code("fix-changed"), "{}", run.stderr());
    assert_eq!(world.text("a.md"), other);
}

/// > A plugin fix passes the same checks as a built-in fix.
///
/// Each plugin fix goes through the same `refusal` function as a built-in fix: an edit whose
/// text holds an unsafe character (`fix.rs`, the replacement-text rule) is skipped whole.
#[test]
fn a_plugin_fix_with_an_unsafe_replacement_character_is_skipped() {
    let world = acme(&[EVALUATIVE], "");
    world.write("a.md", DOC);
    world.script(
        "acme",
        &json!({ "fix": { "edits": [{ "find": "robust", "with": "acme\u{1b}[31mfixed" }] } }),
    );
    world.fix("a.md", &[]);
    assert_eq!(world.fix_requests("acme").len(), 1, "the fixer was asked");
    assert_eq!(world.text("a.md"), DOC);
}

/// > Each plugin fix goes through the same `refusal` function as a built-in fix ... It is skipped
/// > whole with the same `SkipReason`.
///
/// A fix whose finding index names no finding: the whole document's result is rejected
/// (protocol 5.2), and the file stays as it was.
#[test]
fn an_edit_that_names_no_finding_rejects_the_document_result() {
    let world = acme(&[EVALUATIVE], "");
    world.write("a.md", DOC);
    world.script(
        "acme",
        &json!({ "fix": { "edits": [{ "find": "robust", "with": "acmefixed", "finding": 99 }] } }),
    );
    let run = world.fix("a.md", &[]);
    assert_eq!(run.code(), Some(2), "{}", run.stderr());
    assert!(
        run.reports_code("plugin-output-invalid"),
        "{}",
        run.stderr()
    );
    assert_eq!(world.text("a.md"), DOC);
}

/// > Section 5.2 rejects a fixer's whole document result for a bad finding index, an edit
/// > outside its span, or an internal overlap.
#[test]
fn an_edit_outside_its_finding_span_rejects_the_document_result() {
    let world = acme(&[EVALUATIVE], "");
    world.write("a.md", "# T\n\nIt is robust.\n");
    // The finding is `robust` at 10..16. The edit covers `It`.
    world.script(
        "acme",
        &json!({ "fix": { "edits": [{ "span": [3, 5], "with": "X", "finding": 0 }] } }),
    );
    let run = world.fix("a.md", &[]);
    assert_eq!(run.code(), Some(2), "{}", run.stderr());
    assert!(
        run.reports_code("plugin-output-invalid"),
        "{}",
        run.stderr()
    );
    assert_eq!(world.text("a.md"), DOC);
}

/// > ... or an internal overlap.
#[test]
fn two_overlapping_edits_in_one_result_reject_the_document_result() {
    let world = acme(&[EVALUATIVE], "");
    world.write("a.md", DOC);
    world.script(
        "acme",
        &json!({ "fix": { "edits": [
            { "span": [10, 14], "with": "A", "finding": 0 },
            { "span": [12, 16], "with": "B", "finding": 0 },
        ] } }),
    );
    let run = world.fix("a.md", &[]);
    assert_eq!(run.code(), Some(2), "{}", run.stderr());
    assert!(
        run.reports_code("plugin-output-invalid"),
        "{}",
        run.stderr()
    );
    assert_eq!(world.text("a.md"), DOC);
}
