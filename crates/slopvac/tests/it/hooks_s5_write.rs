//! Hook wiring S5, write primitives, actions and plan, check, apply (design r3, sections 6.2,
//! 6.4 and 6.5, without the journal and recovery, which `hooks_s5_journal.rs` covers).
//!
//! Each test quotes the contract sentence it pins, and asserts on exit codes, the `error[...]`
//! codes, the tree and the plugin's request log. Races use the stage hook that
//! `hooks_s5/mod.rs` describes.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![cfg(unix)]

use crate::hooks_s5;
use slopvac_fs::fork_fence::FencedCommand as _;

use std::fs;

use hooks_s5::{BEGIN, END, Hook, Node, World, block, merge, remove, tree, write};
use serde_json::Value;

/// Every number in `value`, and every string that parses as one.
fn numbers(value: &Value, out: &mut Vec<u64>) {
    match value {
        Value::Number(n) => out.extend(n.as_u64()),
        Value::String(s) => out.extend(s.parse::<u64>()),
        Value::Array(a) => a.iter().for_each(|v| numbers(v, out)),
        Value::Object(o) => o.values().for_each(|v| numbers(v, out)),
        _ => {}
    }
}

/// > **Create new.** The file is staged in the parent, then renamed without replace.
///
/// A `write` to a path that does not exist creates it, with its missing parents.
#[test]
fn a_write_creates_a_new_file_and_its_missing_parents() {
    let world = World::new();
    world.plan(&[write("a/b/new.md", "hello\n")]);

    world.setup(&["--apply"]).assert_ok();

    assert_eq!(world.read("a/b/new.md"), "hello\n");
    assert!(world.project().join("a/b").is_dir());
}

/// > A `write` to an existing file is refused with `recipe-target-exists`, unless a `done`
/// > journal entry of the same plugin and harness owns it.
#[test]
fn a_write_to_an_existing_file_is_refused_with_recipe_target_exists() {
    let world = World::new();
    world.put("there.md", "mine\n");
    world.plan(&[write("there.md", "theirs\n")]);
    let before = world.tree();

    let run = world.setup(&["--apply"]);

    run.assert_refused("recipe-target-exists");
    assert_eq!(world.tree(), before);
}

/// > A target that exists at commit fails with `recipe-target-changed`. / A target created
/// > between validation and commit, through the `fsx` stage hook
///
/// The foreign file keeps its bytes.
#[test]
fn a_target_created_between_validation_and_commit_fails_with_recipe_target_changed() {
    let world = World::new();
    world.plan(&[write("race.md", "plan\n")]);
    let hook = Hook::new().on("staged", "race.md", "printf 'foreign\\n' > race.md");

    let run = world.setup_hooked(&["--apply"], &hook);

    run.assert_refused("recipe-target-changed");
    assert_eq!(world.read("race.md"), "foreign\n");
    assert_ne!(world.state_of("race.md").as_deref(), Some("done"));
}

/// > Missing parent directories are created one component at a time under the handle, and
/// > the journal records each one with its device and inode.
///
/// The entry of the file holds the inode of each directory that setup created.
#[test]
fn heavy_the_journal_records_each_created_parent_with_its_identity() {
    let world = World::new();
    world.plan(&[write("a/b/new.md", "x\n")]);
    world.setup(&["--apply"]).assert_ok();

    let entries = world.journal();
    let entry = entries.iter().find(|e| e.path == "a/b/new.md").unwrap();
    let mut seen = Vec::new();
    numbers(&entry.raw, &mut seen);
    for dir in ["a", "a/b"] {
        let (dev, ino) = world.identity(dir);
        assert!(seen.contains(&ino), "inode of {dir} not in {}", entry.raw);
        assert!(seen.contains(&dev), "device of {dir} not in {}", entry.raw);
    }
    let dirs: Vec<(String, u64, u64)> = entry.raw["created_dirs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| {
            (
                d["path"].as_str().unwrap().to_owned(),
                d["device"].as_u64().unwrap(),
                d["inode"].as_u64().unwrap(),
            )
        })
        .collect();
    let want: Vec<(String, u64, u64)> = ["a", "a/b"]
        .into_iter()
        .map(|d| {
            let (dev, ino) = world.identity(d);
            (d.to_owned(), dev, ino)
        })
        .collect();
    assert_eq!(dirs, want, "parents first, each with its device and inode");
}

/// > **Identity guard.** ... The `write_atomic_if` guard and the removal check compare all
/// > four again right before the rename or unlink. A mismatch is `recipe-target-changed`.
///
/// An owned file whose bytes change in place, with the same length, fails the guard.
#[test]
fn heavy_the_guard_compares_the_hash_of_an_owned_file() {
    let world = World::new();
    world.plan(&[write("f.md", "aaaa\n")]);
    world.setup(&["--apply"]).assert_ok();
    world.plan(&[write("f.md", "new!\n")]);
    let hook = Hook::new().on(
        "staged",
        "f.md",
        "printf 'bbbb\\n' | dd of=f.md conv=notrunc 2>/dev/null",
    );

    let run = world.setup_hooked(&["--apply"], &hook);

    run.assert_refused("recipe-target-changed");
    assert_eq!(world.read("f.md"), "bbbb\n");
}

/// > ... compare all four again right before the rename ... (device, inode, length, SHA-256)
///
/// An owned file replaced by a copy with equal bytes has another inode and fails the guard.
#[test]
fn heavy_the_guard_compares_the_inode_of_an_owned_file() {
    let world = World::new();
    world.plan(&[write("f.md", "same\n")]);
    world.setup(&["--apply"]).assert_ok();
    world.plan(&[write("f.md", "next\n")]);
    let hook = Hook::new().on("staged", "f.md", "cp f.md copy.tmp && mv copy.tmp f.md");
    let ino = world.identity("f.md").1;

    let run = world.setup_hooked(&["--apply"], &hook);

    run.assert_refused("recipe-target-changed");
    assert_ne!(world.identity("f.md").1, ino);
    assert_eq!(world.read("f.md"), "same\n");
}

/// > ... compare all four again right before the rename ... (length)
///
/// An owned file that gains bytes fails the guard.
#[test]
fn heavy_the_guard_compares_the_length_of_an_owned_file() {
    let world = World::new();
    world.plan(&[write("f.md", "one\n")]);
    world.setup(&["--apply"]).assert_ok();
    world.plan(&[write("f.md", "two\n")]);
    let hook = Hook::new().on("staged", "f.md", "printf 'more\\n' >> f.md");

    let run = world.setup_hooked(&["--apply"], &hook);

    run.assert_refused("recipe-target-changed");
    assert_eq!(world.read("f.md"), "one\nmore\n");
}

/// > An owned file is replaced only when its identity still matches the entry.
///
/// An owned file that a user rewrote before the run is not owned any more.
#[test]
fn heavy_an_owned_file_that_changed_before_the_run_is_not_replaced() {
    let world = World::new();
    world.plan(&[write("f.md", "v1\n")]);
    world.setup(&["--apply"]).assert_ok();
    world.put("f.md", "user edit\n");
    world.plan(&[write("f.md", "v2\n")]);

    let run = world.setup(&["--apply"]);

    run.assert_refused("recipe-target-exists");
    assert_eq!(world.read("f.md"), "user edit\n");
}

/// > An owned file is replaced only when its identity still matches the entry.
///
/// Boundary: an untouched owned file is replaced, and the entry stays `done`.
#[test]
fn heavy_an_owned_file_with_a_matching_identity_is_replaced() {
    let world = World::new();
    world.plan(&[write("f.md", "v1\n")]);
    world.setup(&["--apply"]).assert_ok();
    world.plan(&[write("f.md", "v2\n")]);

    world.setup(&["--apply"]).assert_ok();

    assert_eq!(world.read("f.md"), "v2\n");
    assert_eq!(world.state_of("f.md").as_deref(), Some("done"));
}

/// > Equal bytes or a marker prove that two contents are equal, not who wrote them.
///
/// A file that a user wrote with the bytes of the plan is not owned: a `write` is refused and
/// `--remove` keeps it.
#[test]
fn equal_bytes_do_not_prove_ownership() {
    let world = World::new();
    world.put("same.md", "same\n");
    world.plan(&[write("same.md", "same\n")]);

    world
        .setup(&["--apply"])
        .assert_refused("recipe-target-exists");
    world.setup(&["--remove"]);

    assert_eq!(world.read("same.md"), "same\n");
    assert_eq!(world.state_of("same.md"), None);
}

/// > `merge` replaces the marked block in an existing file, or creates the file.
///
/// The text outside the block is kept.
#[test]
fn a_merge_replaces_the_marked_block_and_keeps_the_rest() {
    let world = World::new();
    world.put("m.md", &format!("top\n{}bottom\n", block("old")));
    world.plan(&[merge("m.md", &block("new"))]);

    world.setup(&["--apply"]).assert_ok();

    assert_eq!(world.read("m.md"), format!("top\n{}bottom\n", block("new")));
}

/// > `merge` ... or creates the file.
#[test]
fn a_merge_creates_a_missing_file() {
    let world = World::new();
    world.plan(&[merge("m.md", &block("new"))]);

    world.setup(&["--apply"]).assert_ok();

    let text = world.read("m.md");
    assert!(text.contains(BEGIN) && text.contains(END) && text.contains("new"));
}

/// > The `write_atomic_if` guard ... compare[s] all four again right before the rename
///
/// A `merge` target that changes between validation and commit fails with
/// `recipe-target-changed`, and the change is kept.
#[test]
fn a_merge_target_that_changes_before_commit_fails_the_guard() {
    let world = World::new();
    world.put("m.md", "top\n");
    world.plan(&[merge("m.md", &block("new"))]);
    let hook = Hook::new().on("staged", "m.md", "printf 'edit\\n' >> m.md");

    let run = world.setup_hooked(&["--apply"], &hook);

    run.assert_refused("recipe-target-changed");
    assert_eq!(world.read("m.md"), "top\nedit\n");
}

/// > `remove` in a plan deletes a file or block that a `done` entry of the same plugin and
/// > harness owns.
///
/// An owned file is deleted by a plan `remove`.
#[test]
fn heavy_a_plan_remove_deletes_an_owned_file() {
    let world = World::new();
    world.plan(&[write("f.md", "x\n")]);
    world.setup(&["--apply"]).assert_ok();
    world.plan(&[remove("f.md")]);

    world.setup(&["--apply"]).assert_ok();

    assert!(!world.exists("f.md"));
}

/// > `remove` in a plan deletes a file or block that a `done` entry ... owns.
///
/// An owned block is deleted and the text around it stays.
#[test]
fn heavy_a_plan_remove_deletes_an_owned_block_only() {
    let world = World::new();
    world.put("m.md", "top\n");
    world.plan(&[merge("m.md", &block("x"))]);
    world.setup(&["--apply"]).assert_ok();
    world.plan(&[remove("m.md")]);

    world.setup(&["--apply"]).assert_ok();

    let text = world.read("m.md");
    assert!(text.contains("top") && !text.contains(BEGIN), "{text}");
}

/// > Anything else is `recipe-remove-unowned`.
///
/// A plan `remove` of a file that no `done` entry owns.
#[test]
fn a_plan_remove_of_an_unowned_file_is_refused() {
    let world = World::new();
    world.put("user.md", "mine\n");
    world.plan(&[remove("user.md")]);

    let run = world.setup(&["--apply"]);

    run.assert_refused("recipe-remove-unowned");
    assert_eq!(world.read("user.md"), "mine\n");
}

/// > `slopvac setup acme:zed --remove` spawns nothing.
#[test]
fn remove_spawns_no_plugin_process() {
    let world = World::new();
    world.plan(&[write("f.md", "x\n")]);
    world.setup(&["--apply"]).assert_ok();
    let (spawns, requests) = (world.spawns(), world.requests().len());

    world.setup(&["--remove"]).assert_ok();

    assert_eq!((world.spawns(), world.requests().len()), (spawns, requests));
}

/// > Otherwise the host deletes the created file or removes the merged block, then prunes
/// > owned directories.
///
/// Created directories go, deepest first, and the project is as it was.
#[test]
fn remove_deletes_the_created_file_and_prunes_created_directories() {
    let world = World::new();
    let before = world.tree();
    world.plan(&[write("a/b/f.md", "x\n")]);
    world.setup(&["--apply"]).assert_ok();

    world.setup(&["--remove"]).assert_ok();

    assert_eq!(world.tree(), before);
    assert_eq!(world.state_of("a/b/f.md"), None);
}

/// > Otherwise the host ... removes the merged block
///
/// The file that a `merge` created is left with no block.
#[test]
fn remove_unmerges_the_block_it_merged() {
    let world = World::new();
    world.put("m.md", "top\n");
    world.plan(&[merge("m.md", &block("x"))]);
    world.setup(&["--apply"]).assert_ok();

    world.setup(&["--remove"]).assert_ok();

    let text = world.read("m.md");
    assert!(text.contains("top") && !text.contains(BEGIN), "{text}");
}

/// > It removes a directory only when the journal recorded it as created, its device and
/// > inode still match, and it is empty
///
/// A created directory that gained a foreign file stays with that file.
#[test]
fn heavy_a_created_directory_that_is_not_empty_is_kept() {
    let world = World::new();
    world.plan(&[write("a/f.md", "x\n")]);
    world.setup(&["--apply"]).assert_ok();
    world.put("a/user.md", "mine\n");

    world.setup(&["--remove"]).assert_ok();

    assert!(!world.exists("a/f.md"));
    assert_eq!(world.read("a/user.md"), "mine\n");
}

/// > ... its device and inode still match ...
///
/// A created directory that was swapped for a new one, with the file moved into it, is another
/// directory: the file goes, the new directory stays.
#[test]
fn a_created_directory_with_another_inode_is_kept() {
    let world = World::new();
    world.plan(&[write("a/f.md", "x\n")]);
    world.setup(&["--apply"]).assert_ok();
    let old = world.identity("a");
    // The old directory stays alive under another name, so the new one cannot reuse its inode.
    fs::rename(world.project().join("a"), world.project().join("a.old")).unwrap();
    fs::create_dir(world.project().join("a")).unwrap();
    fs::rename(
        world.project().join("a.old/f.md"),
        world.project().join("a/f.md"),
    )
    .unwrap();
    assert_ne!(world.identity("a"), old);

    world.setup(&["--remove"]).assert_ok();

    assert!(!world.exists("a/f.md"));
    assert!(
        world.project().join("a").is_dir(),
        "a directory setup did not create was pruned"
    );
}

/// > `--remove` ... A file whose identity no longer matches stays, keeps its entry, and is
/// > reported as `recipe-remove-changed`.
///
/// `--remove` after a user edit.
#[test]
fn remove_after_a_user_edit_keeps_the_file_and_the_entry() {
    let world = World::new();
    world.plan(&[write("f.md", "x\n")]);
    world.setup(&["--apply"]).assert_ok();
    world.put("f.md", "edited\n");

    let run = world.setup(&["--remove"]);

    run.assert_refused("recipe-remove-changed");
    assert_eq!(world.read("f.md"), "edited\n");
    assert_eq!(world.state_of("f.md").as_deref(), Some("done"));
}

/// > The removal check compare[s] all four again right before the ... unlink.
///
/// A file replaced between the removal's `pending` record and its unlink survives.
#[test]
fn heavy_a_file_swapped_before_the_unlink_survives_the_removal() {
    let world = World::new();
    world.plan(&[write("f.md", "x\n")]);
    world.setup(&["--apply"]).assert_ok();
    let hook = Hook::new().on(
        "pending",
        "f.md",
        "printf 'foreign\\n' > g.tmp && mv g.tmp f.md",
    );

    let run = world.setup_hooked(&["--remove"], &hook);

    run.assert_refused("recipe-remove-changed");
    assert_eq!(world.read("f.md"), "foreign\n");
}

/// > A write validates, stages the temporary file, records `pending` with both identities,
/// > runs the guard, renames, and records `done`.
#[test]
fn a_write_runs_its_steps_in_the_documented_order() {
    let world = World::new();
    world.plan(&[write("f.md", "x\n")]);

    world.setup_hooked(&["--apply"], &Hook::new()).assert_ok();

    assert_eq!(
        world.hook_calls(),
        [
            "staged f.md",
            "pending f.md",
            "guarded f.md",
            "renamed f.md",
            "done f.md"
        ]
    );
}

/// > A removal records `pending` ..., runs the path checks and the guard, unlinks, prunes
/// > owned directories, and deletes the entry.
#[test]
fn a_removal_runs_its_steps_in_the_documented_order() {
    let world = World::new();
    world.plan(&[write("a/f.md", "x\n")]);
    world.setup(&["--apply"]).assert_ok();
    let _ = fs::remove_file(world.logs().join("hook-calls"));

    world.setup_hooked(&["--remove"], &Hook::new()).assert_ok();

    assert_eq!(
        world.hook_calls(),
        [
            "pending a/f.md",
            "guarded a/f.md",
            "unlinked a/f.md",
            "pruned a/f.md",
            "deleted a/f.md"
        ]
    );
}

/// > **Write gate.** The host writes a plugin plan only under `--apply`, and asks no question.
///
/// Without `--apply` the plugin is asked, and nothing is written or journalled.
#[test]
fn without_apply_nothing_is_written() {
    let world = World::new();
    world.plan(&[write("f.md", "x\n")]);
    let before = world.tree();

    let run = world.setup(&[]);

    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert_eq!(world.tree(), before);
    assert!(world.journal().is_empty());
    assert_eq!(world.requests().len(), 1);
}

/// > `--apply` ... asks no question.
///
/// The run needs no input: it finishes with a closed standard input.
#[test]
fn apply_asks_no_question() {
    let world = World::new();
    world.plan(&[write("f.md", "x\n")]);

    let out = world
        .slopvac()
        .args(["setup", "acme:zed", "--apply"])
        .stdin(std::process::Stdio::null())
        .output_fenced()
        .unwrap();

    assert_eq!(out.status.code(), Some(0));
    assert_eq!(world.read("f.md"), "x\n");
}

/// > **`--check`.** Plans and compares without writing. A `write` target must match ... Drift
/// > exits 1.
#[test]
fn heavy_check_of_a_matching_write_exits_0_and_a_changed_or_absent_one_exits_1() {
    let world = World::new();
    world.plan(&[write("f.md", "x\n")]);
    assert_eq!(
        world.setup(&["--check"]).code,
        Some(1),
        "absent write target"
    );
    world.setup(&["--apply"]).assert_ok();
    let installed = world.tree();

    assert_eq!(world.setup(&["--check"]).code, Some(0));
    assert_eq!(world.tree(), installed);
    world.put("f.md", "edited\n");
    assert_eq!(world.setup(&["--check"]).code, Some(1));
    assert_eq!(world.read("f.md"), "edited\n");
}

/// > ... a `merge` target must hold the block from the plan
#[test]
fn heavy_check_of_a_merge_target_needs_the_block() {
    let world = World::new();
    world.put("m.md", "top\n");
    world.plan(&[merge("m.md", &block("x"))]);
    assert_eq!(world.setup(&["--check"]).code, Some(1), "no block yet");
    world.setup(&["--apply"]).assert_ok();
    assert_eq!(world.setup(&["--check"]).code, Some(0));
    world.put("m.md", "top\n");
    assert_eq!(world.setup(&["--check"]).code, Some(1), "block gone");
}

/// > ... and a `remove` target must be absent.
#[test]
fn heavy_check_of_a_remove_target_needs_it_absent() {
    let world = World::new();
    world.put("gone.md", "here\n");
    world.plan(&[remove("gone.md")]);
    assert_eq!(world.setup(&["--check"]).code, Some(1));
    fs::remove_file(world.project().join("gone.md")).unwrap();
    assert_eq!(world.setup(&["--check"]).code, Some(0));
}

/// > **`--check`.** Plans and compares without writing.
///
/// A check writes no journal entry and creates no directory.
#[test]
fn check_writes_nothing() {
    let world = World::new();
    world.plan(&[write("new/dir/f.md", "x\n")]);
    let before = world.tree();

    assert_eq!(
        world.setup(&["--check"]).code,
        Some(1),
        "an absent write target is drift"
    );

    assert_eq!(world.tree(), before);
    assert!(world.journal().is_empty());
}

/// > On the first failure the host stops. It keeps the files already committed, with their
/// > entries, and rolls nothing back. ... the command exits 2 with `recipe-apply-partial`.
/// > / A failure at the second of three files
///
/// The first file stays with a `done` entry, the third is not attempted.
#[test]
fn a_failure_at_the_second_of_three_files_keeps_the_first_and_skips_the_third() {
    let world = World::new();
    world.plan(&[
        write("one.md", "1\n"),
        write("two.md", "2\n"),
        write("three.md", "3\n"),
    ]);
    let hook = Hook::new().on("staged", "two.md", "printf 'foreign\\n' > two.md");

    let run = world.setup_hooked(&["--apply"], &hook);

    run.assert_refused("recipe-apply-partial");
    assert_eq!(world.read("one.md"), "1\n");
    assert_eq!(world.state_of("one.md").as_deref(), Some("done"));
    assert_eq!(world.read("two.md"), "foreign\n");
    assert!(!world.exists("three.md"));
    assert_ne!(world.state_of("three.md").as_deref(), Some("done"));
}

/// > Commits then run in plan order
///
/// Three files are committed in the order of the plan.
#[test]
fn commits_run_in_plan_order() {
    let world = World::new();
    world.plan(&[
        write("c.md", "c\n"),
        write("a.md", "a\n"),
        write("b.md", "b\n"),
    ]);

    world.setup_hooked(&["--apply"], &Hook::new()).assert_ok();

    let done: Vec<_> = world
        .hook_calls()
        .into_iter()
        .filter(|c| c.starts_with("done "))
        .collect();
    assert_eq!(done, ["done c.md", "done a.md", "done b.md"]);
}

/// > A failure at the second of three files, then a resumed `--apply`
///
/// After the foreign file is gone, the same plan completes, and the first file is written
/// again only through its own entry.
#[test]
fn heavy_a_resumed_apply_completes_the_plan() {
    let world = World::new();
    world.plan(&[
        write("one.md", "1\n"),
        write("two.md", "2\n"),
        write("three.md", "3\n"),
    ]);
    let hook = Hook::new().on("staged", "two.md", "printf 'foreign\\n' > two.md");
    world
        .setup_hooked(&["--apply"], &hook)
        .assert_refused("recipe-apply-partial");
    fs::remove_file(world.project().join("two.md")).unwrap();

    world.setup(&["--apply"]).assert_ok();

    for (path, text) in [("one.md", "1\n"), ("two.md", "2\n"), ("three.md", "3\n")] {
        assert_eq!(world.read(path), text);
        assert_eq!(world.state_of(path).as_deref(), Some("done"));
    }
}

/// > A copied, cloned or moved checkout therefore owns nothing.
///
/// A clone of an installed project: a `write` over a file the clone holds is refused.
#[test]
fn nightly_a_cloned_checkout_owns_nothing() {
    let world = World::new();
    world.plan(&[write("f.md", "x\n")]);
    world.setup(&["--apply"]).assert_ok();
    let clone = world.project().with_file_name("clone");
    let status = std::process::Command::new("cp")
        .arg("-a")
        .arg(world.project())
        .arg(&clone)
        .status_fenced()
        .unwrap();
    assert!(status.success());
    // The clone is a checkout of its own, so the user trusts the plugin there too.
    assert!(
        world.trust_in(&clone),
        "the plugin cannot be trusted in the clone"
    );
    let before = tree(&clone);

    let run = world.setup_in(&clone, &["--apply"], None);

    run.assert_refused("recipe-target-exists");
    assert_eq!(tree(&clone), before);
    assert!(matches!(before.get("f.md"), Some(Node::File(_))));
}

/// > A copied, cloned or moved checkout therefore owns nothing.
///
/// A moved checkout: `--remove` there deletes nothing.
#[test]
fn a_moved_checkout_owns_nothing() {
    let world = World::new();
    world.plan(&[write("f.md", "x\n")]);
    world.setup(&["--apply"]).assert_ok();
    let moved = world.project().with_file_name("moved");
    fs::rename(world.project(), &moved).unwrap();

    world.setup_in(&moved, &["--remove"], None);

    assert_eq!(fs::read_to_string(moved.join("f.md")).unwrap(), "x\n");
}

mod compat {
    mod preserve {
        use super::super::*;

        /// A plugin recipe's `--remove` deletes what its journal records as written and unmerges
        /// the block it merged, and keeps the user's own text and files.
        /// PR-justified: four binary runs: the plugin's sync and trust, then `setup --apply` and
        /// `setup --remove`. Only a real remove after a real apply reads the journal that this row
        /// depends on.
        /// Compat: behavior:setup-list-remove-check
        #[test]
        fn a_recipe_remove_takes_back_only_what_its_journal_owns() {
            let world = World::new();
            world.put("m.md", "top\n");
            world.put("user.md", "mine\n");
            world.plan(&[write("docs/f.md", "x\n"), merge("m.md", &block("x"))]);
            world.setup(&["--apply"]).assert_ok();
            assert!(world.exists("docs/f.md"));

            world.setup(&["--remove"]).assert_ok();

            assert!(!world.exists("docs/f.md"));
            assert!(!world.exists("docs"));
            let merged = world.read("m.md");
            assert!(merged.contains("top") && !merged.contains(BEGIN) && !merged.contains(END));
            assert_eq!(world.read("user.md"), "mine\n");
        }
    }
}
