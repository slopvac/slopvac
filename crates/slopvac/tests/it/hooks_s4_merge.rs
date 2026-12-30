//! Hook wiring S4, the fixer: merge order, `refusal` checks, the insertion tie and the
//! changed-line check. Written from `hook-wiring-design-r3.md` section 4 ("Merge") alone. Each
//! test asserts on the bytes left on disk.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::hooks_s4;

use hooks_s4::{INFLATION, MARKETING, Plugin, STE_ON, World, acme, fixer_entry};
use serde_json::json;

const DOC: &str = "# T\n\nIt is effortless.\n";

fn two_fixers(first_rule: &str, second_rule: &str) -> World {
    let config = format!(
        "{}{}",
        fixer_entry("acme:one", &[first_rule]),
        fixer_entry("acme:two", &[second_rule])
    );
    let world = World::new(&[Plugin::fixers("acme", &["one", "two"])], &config);
    world.trust();
    world
}

/// > Built-in edits come first.
///
/// The plugin edit on `leverage` overlaps the built-in substitution and is skipped.
#[test]
fn heavy_a_plugin_edit_that_overlaps_a_built_in_edit_is_skipped() {
    let world = acme(&[INFLATION], STE_ON);
    world.write("a.md", "# T\n\nWe leverage it.\n");
    world.script(
        "acme",
        &json!({ "fix": { "edits": [{ "find": "leverage", "with": "acmefixed" }] } }),
    );
    world.fix("a.md", &[]);
    assert_eq!(world.text("a.md"), "# T\n\nWe use it.\n");
}

/// > Built-in edits come first. Then each fixer's fixes follow ...
///
/// A plugin edit elsewhere applies beside the built-in one.
#[test]
fn a_plugin_edit_and_a_built_in_edit_apply_together() {
    let world = acme(&[MARKETING], STE_ON);
    world.write("a.md", "# T\n\nWe leverage it.\n\nIt is effortless.\n");
    world.script(
        "acme",
        &json!({ "fix": { "edits": [{ "find": "effortless", "with": "acmefixed" }] } }),
    );
    world.fix("a.md", &[]);
    assert_eq!(
        world.text("a.md"),
        "# T\n\nWe use it.\n\nIt is acmefixed.\n"
    );
}

/// > Then each fixer's fixes follow, in config order.
///
/// Both fixers edit the same word; the first in config order wins.
#[test]
fn nightly_the_first_fixer_in_config_order_wins_an_overlap() {
    let world = two_fixers(MARKETING, INFLATION);
    world.write("a.md", DOC);
    world.script(
        "acme",
        &json!({
            "one": { "edits": [{ "find": "effortless", "with": "first" }] },
            "two": { "edits": [{ "find": "effortless", "with": "second" }] },
        }),
    );
    world.fix("a.md", &[]);
    assert_eq!(world.text("a.md"), "# T\n\nIt is first.\n");
}

/// > ... in config order: the same two fixers, listed the other way round.
#[test]
fn heavy_swapping_the_config_order_swaps_the_winner() {
    let world = two_fixers(INFLATION, MARKETING);
    world.write("a.md", DOC);
    world.script(
        "acme",
        &json!({
            "one": { "edits": [{ "find": "effortless", "with": "first" }] },
            "two": { "edits": [{ "find": "effortless", "with": "second" }] },
        }),
    );
    world.fix("a.md", &[]);
    assert_eq!(world.text("a.md"), "# T\n\nIt is first.\n");
}

/// > It is skipped whole with the same `SkipReason` when ... an edit overlaps an accepted edit
/// > (`Overlap`).
///
/// The second fixer's fix has two edits. One overlaps the accepted edit, so neither applies.
#[test]
fn nightly_a_fix_with_one_overlapping_edit_is_skipped_whole() {
    let world = two_fixers(MARKETING, INFLATION);
    world.write("a.md", DOC);
    // `effortless` is at 11..21. The first fixer takes `ess`; the second wants `effortl` and
    // `ess`.
    world.script(
        "acme",
        &json!({
            "one": { "edits": [{ "span": [18, 21], "with": "A" }] },
            "two": { "groups": [[
                { "span": [11, 18], "with": "B", "rule": INFLATION },
                { "span": [18, 21], "with": "C", "rule": INFLATION },
            ]] },
        }),
    );
    world.fix("a.md", &[]);
    assert_eq!(world.text("a.md"), "# T\n\nIt is effortlA.\n");
}

/// > Two insertions at one offset overlap, and the later one is skipped as `Overlap`.
#[test]
fn heavy_two_insertions_at_one_offset_keep_only_the_first() {
    let world = two_fixers(MARKETING, INFLATION);
    world.write("a.md", DOC);
    world.script(
        "acme",
        &json!({
            "one": { "edits": [{ "find": "effortless", "side": "end", "with": "A" }] },
            "two": { "edits": [{ "find": "effortless", "side": "end", "with": "B" }] },
        }),
    );
    world.fix("a.md", &[]);
    assert_eq!(world.text("a.md"), "# T\n\nIt is effortlessA.\n");
}

/// > An insertion at the start or end of an accepted replacement does not overlap, and it
/// > applies before the replacement's text.
///
/// Start of the replacement.
#[test]
fn nightly_an_insertion_at_the_start_of_an_accepted_replacement_applies_before_it() {
    let world = two_fixers(MARKETING, INFLATION);
    world.write("a.md", DOC);
    world.script(
        "acme",
        &json!({
            "one": { "edits": [{ "find": "effortless", "with": "acmefixed" }] },
            "two": { "edits": [{ "find": "effortless", "side": "start", "with": "B" }] },
        }),
    );
    world.fix("a.md", &[]);
    assert_eq!(world.text("a.md"), "# T\n\nIt is Bacmefixed.\n");
}

/// > An insertion at the start or end of an accepted replacement does not overlap.
///
/// End of the replacement: the insertion lands after the replaced span, at its own offset.
#[test]
fn nightly_an_insertion_at_the_end_of_an_accepted_replacement_does_not_overlap() {
    let world = two_fixers(MARKETING, INFLATION);
    world.write("a.md", DOC);
    world.script(
        "acme",
        &json!({
            "one": { "edits": [{ "find": "effortless", "with": "acmefixed" }] },
            "two": { "edits": [{ "find": "effortless", "side": "end", "with": "B" }] },
        }),
    );
    world.fix("a.md", &[]);
    assert_eq!(world.text("a.md"), "# T\n\nIt is acmefixedB.\n");
}

/// Base text with a two-line finding `in order\nto` on lines 3 and 4.
const TWO_LINE: &str = "# T\n\nWe wrote it in order\nto read it.\n";
const COMPOUND: &str = "core:orwell.compound-preposition";

fn diff_world(worktree: &str, edit: &serde_json::Value) -> (World, String) {
    let world = acme(&[COMPOUND], "");
    world.write("a.md", TWO_LINE);
    world.commit_all();
    world.write("a.md", worktree);
    world.script("acme", &json!({ "fix": { "edits": [edit] } }));
    (world, worktree.to_owned())
}

/// > Under `--diff`, an edit touches a line outside the changed lines (`OutsideChangedLines`).
/// > ... A two-line edit that touches one changed line and one unchanged line is skipped.
///
/// Line 3 changed, line 4 did not. The unchanged line's bytes stay.
#[test]
fn nightly_a_two_line_edit_touching_an_unchanged_line_is_skipped() {
    let (world, text) = diff_world(
        "# T\n\nWe built it in order\nto read it.\n",
        &json!({ "find": "in order\nto", "with": "to" }),
    );
    let run = world.fix("a.md", &["--diff-working-tree"]);
    assert_eq!(world.text("a.md"), text, "{}", run.stderr());
    assert_eq!(world.fix_requests("acme").len(), 1);
}

/// > The check is `lines_changed`, so every line from the edit's first to its last must be
/// > changed.
///
/// Boundary: both lines changed, the edit applies.
#[test]
fn nightly_a_two_line_edit_on_two_changed_lines_applies() {
    let (world, _) = diff_world(
        "# T\n\nWe built it in order\nto see it.\n",
        &json!({ "find": "in order\nto", "with": "to" }),
    );
    world.fix("a.md", &["--diff-working-tree"]);
    assert_eq!(world.text("a.md"), "# T\n\nWe built it to see it.\n");
}

/// > ... every line from the edit's first to its last must be changed.
///
/// Boundary: a one-line edit on the changed line of a two-line finding applies.
#[test]
fn nightly_a_one_line_edit_on_the_changed_line_of_a_two_line_finding_applies() {
    let (world, _) = diff_world(
        "# T\n\nWe built it in order\nto read it.\n",
        &json!({ "find": "in order", "with": "to" }),
    );
    world.fix("a.md", &["--diff-working-tree"]);
    assert_eq!(world.text("a.md"), "# T\n\nWe built it to\nto read it.\n");
}

/// > A file whose plugin edits are all skipped and that has no built-in edit is unchanged text.
///
/// Nothing is written: the modification time stays.
#[test]
fn nightly_a_file_whose_plugin_edits_are_all_skipped_is_not_rewritten() {
    let (world, text) = diff_world(
        "# T\n\nWe built it in order\nto read it.\n",
        &json!({ "find": "in order\nto", "with": "to" }),
    );
    let before = world.mtime("a.md");
    world.fix("a.md", &["--diff-working-tree"]);
    assert_eq!(world.fix_requests("acme").len(), 1, "the fixer was asked");
    assert_eq!(world.text("a.md"), text);
    assert_eq!(world.mtime("a.md"), before);
}
