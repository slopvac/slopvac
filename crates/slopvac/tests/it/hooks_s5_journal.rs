//! Hook wiring S5, the ownership journal (design r3, sections 6.4 and 6.5): where it lives,
//! what keys it, the lock, and recovery after a stop at each step.
//!
//! A stop is the stage hook that ends the process right after a named step (see
//! `hooks_s5/mod.rs`). Races run in a hook too, so no test sleeps.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![cfg(unix)]

use crate::hooks_s5;

use std::fs;

use hooks_s5::{Hook, Node, World, block, merge, write};
use rstest::rstest;
use serde_json::Value;

/// Replace the number `ino`, bare or quoted, wherever it appears in `v`.
fn bump(v: &mut Value, ino: u64) {
    match v {
        Value::Number(n) if n.as_u64() == Some(ino) => *v = Value::from(ino + 1),
        Value::String(s) if *s == ino.to_string() => *v = Value::from((ino + 1).to_string()),
        Value::Array(a) => a.iter_mut().for_each(|x| bump(x, ino)),
        Value::Object(o) => o.values_mut().for_each(|x| bump(x, ino)),
        _ => {}
    }
}

/// The lines of `error[<code>]` that the nested run of a hook wrote.
fn inner_codes(world: &World) -> Vec<String> {
    fs::read_to_string(world.logs().join("inner.err"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.strip_prefix("error["))
        .filter_map(|l| l.split_once("]:"))
        .map(|(c, _)| c.to_owned())
        .collect()
}

/// The files of the project other than the plan's, the plugin's and the config.
fn strays(world: &World, known: &[&str]) -> Vec<String> {
    world
        .tree()
        .into_iter()
        .filter(|(path, node)| {
            matches!(node, Node::File(_))
                && !path.starts_with("plugins/")
                && !path.starts_with(".slopvac/")
                && path != "slopvac.toml"
                && !known.contains(&path.as_str())
        })
        .map(|(path, _)| path)
        .collect()
}

/// > The journal is trusted per-user state, never a file in the checkout. It lives at
/// > `<state_dir>/setup-journal/<key>.json`
///
/// One journal file appears under the per-user state, and none in the project.
#[test]
fn the_journal_is_per_user_state_and_not_a_file_in_the_checkout() {
    let world = World::new();
    world.plan(&[write("f.md", "x\n")]);
    let before = world.tree();

    world.setup(&["--apply"]).assert_ok();

    assert_eq!(world.journal_files().len(), 1);
    let new: Vec<_> = world
        .tree()
        .into_keys()
        .filter(|k| !before.contains_key(k))
        .collect();
    assert_eq!(
        new,
        ["f.md"],
        "setup left more than its file in the checkout"
    );
}

/// > `<state_dir>` is the directory that holds the trust store
///
/// The journal sits beside the trust store of `plugins trust`.
#[test]
fn the_journal_sits_in_the_state_directory_of_the_trust_store() {
    let world = World::new();
    world.plan(&[write("f.md", "x\n")]);
    world.setup(&["--apply"]).assert_ok();

    let journal = &world.journal_files()[0];
    let state_dir = journal.parent().unwrap().parent().unwrap();
    let siblings: Vec<_> = fs::read_dir(state_dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n != "setup-journal")
        .collect();
    assert!(
        !siblings.is_empty(),
        "no trust store beside {}",
        journal.display()
    );
}

/// > The key is the SHA-256 of the root directory's device, inode and canonical path. The
/// > file repeats those three values
#[test]
fn the_journal_is_keyed_by_a_sha256_and_repeats_the_root_identity() {
    let world = World::new();
    world.plan(&[write("f.md", "x\n")]);
    world.setup(&["--apply"]).assert_ok();

    let file = &world.journal_files()[0];
    let stem = file.file_stem().unwrap().to_string_lossy().into_owned();
    assert_eq!(stem.len(), 64, "{stem}");
    assert!(stem.bytes().all(|b| b.is_ascii_hexdigit()), "{stem}");
    let text = fs::read_to_string(file).unwrap();
    let root = fs::canonicalize(world.project()).unwrap();
    let meta = std::os::unix::fs::MetadataExt::ino(&fs::metadata(&root).unwrap());
    assert!(
        text.contains(&root.to_string_lossy().into_owned()),
        "no canonical path"
    );
    assert!(text.contains(&meta.to_string()), "no root inode");
    let value: Value = serde_json::from_str(&text).unwrap();
    let dev = std::os::unix::fs::MetadataExt::dev(&fs::metadata(&root).unwrap());
    assert_eq!(
        value["root"]["path"].as_str(),
        Some(&*root.to_string_lossy())
    );
    assert_eq!(value["root"]["inode"].as_u64(), Some(meta));
    assert_eq!(value["root"]["device"].as_u64(), Some(dev));
    let key = format!("{dev}:{meta}:{}", root.display());
    assert_eq!(
        stem,
        sha256_hex(key.as_bytes()),
        "the key hashes device, inode and path"
    );
}

/// The lowercase hex SHA-256 of `bytes`.
fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    use std::fmt::Write as _;
    sha2::Sha256::digest(bytes)
        .iter()
        .fold(String::new(), |mut out, b| {
            write!(out, "{b:02x}").unwrap();
            out
        })
}

/// > a journal whose values differ from the open root is not read.
///
/// The root inode in the file is changed: the entries own nothing, so `--remove` keeps the
/// file.
#[test]
fn a_journal_whose_root_identity_differs_is_not_read() {
    let world = World::new();
    world.plan(&[write("f.md", "x\n")]);
    world.setup(&["--apply"]).assert_ok();
    let root = fs::canonicalize(world.project()).unwrap();
    let ino = std::os::unix::fs::MetadataExt::ino(&fs::metadata(&root).unwrap());
    let file = world.journal_files().remove(0);
    let text = fs::read_to_string(&file).unwrap();
    // Replace the root inode, as a number or as a quoted number, wherever it appears.
    let mut value: Value = serde_json::from_str(&text).unwrap();
    bump(&mut value, ino);
    assert_ne!(
        value,
        serde_json::from_str::<Value>(&text).unwrap(),
        "no root inode found"
    );
    fs::write(&file, value.to_string()).unwrap();

    world.setup(&["--remove"]);

    assert_eq!(world.read("f.md"), "x\n");
}

/// > `--apply` and `--remove` take an exclusive `flock` ... A second command on the same
/// > checkout exits 2 with `recipe-journal-busy`.
///
/// A second `--apply` runs inside the first, at its `pending` step.
#[test]
fn heavy_a_second_apply_while_one_runs_is_refused_with_recipe_journal_busy() {
    let world = World::new();
    world.plan(&[write("f.md", "x\n")]);
    let err = world.logs().join("inner.err");
    let hook = Hook::new().on(
        "pending",
        "f.md",
        &format!(
            "nested setup acme:zed --apply 2> '{}'; echo $? > '{}/inner.code'",
            err.display(),
            world.logs().display()
        ),
    );

    world.setup_hooked(&["--apply"], &hook).assert_ok();

    assert_eq!(
        fs::read_to_string(world.logs().join("inner.code"))
            .unwrap()
            .trim(),
        "2"
    );
    assert!(inner_codes(&world).contains(&"recipe-journal-busy".to_owned()));
    assert_eq!(world.read("f.md"), "x\n");
}

/// > `--apply` and `--remove` take an exclusive `flock`
///
/// A `--remove` inside a running `--apply` is refused the same way.
#[test]
fn a_remove_while_an_apply_runs_is_refused_with_recipe_journal_busy() {
    let world = World::new();
    world.plan(&[write("f.md", "x\n")]);
    let err = world.logs().join("inner.err");
    let hook = Hook::new().on(
        "pending",
        "f.md",
        &format!(
            "nested setup acme:zed --remove 2> '{}'; echo $? > '{}/inner.code'",
            err.display(),
            world.logs().display()
        ),
    );

    world.setup_hooked(&["--apply"], &hook).assert_ok();

    assert_eq!(
        fs::read_to_string(world.logs().join("inner.code"))
            .unwrap()
            .trim(),
        "2"
    );
    assert!(inner_codes(&world).contains(&"recipe-journal-busy".to_owned()));
}

/// > ... and hold[s] it until the last update.
///
/// After a run the lock is free: the next run is not busy. After a crash the lock is free
/// too, because it belongs to the dead process.
#[test]
fn nightly_the_lock_is_free_after_a_run_and_after_a_crash() {
    let world = World::new();
    world.plan(&[write("f.md", "x\n")]);
    world.setup_hooked(&["--apply"], &Hook::new().stop_at("pending", "f.md"));

    let run = world.setup(&["--apply"]);

    assert!(
        !run.codes.iter().any(|c| c == "recipe-journal-busy"),
        "{}",
        run.stderr
    );
    run.assert_ok();
    world.setup(&["--check"]).assert_ok();
}

/// > Each entry records: plugin id, harness and trust hash; path and action ... state
///
/// A new file gets a `create` entry, an owned replacement a `replace` entry, a merge a `merge`
/// entry.
#[test]
fn heavy_an_entry_records_plugin_harness_and_action() {
    let world = World::new();
    world.put("m.md", "top\n");
    world.plan(&[write("c.md", "1\n"), merge("m.md", &block("x"))]);
    world.setup(&["--apply"]).assert_ok();
    world.plan(&[write("c.md", "2\n"), merge("m.md", &block("x"))]);
    world.setup(&["--apply"]).assert_ok();

    let entries = world.journal();
    let c = entries
        .iter()
        .find(|e| e.path == "c.md")
        .unwrap()
        .raw
        .to_string();
    let m = entries
        .iter()
        .find(|e| e.path == "m.md")
        .unwrap()
        .raw
        .to_string();
    for raw in [&c, &m] {
        assert!(raw.contains("\"acme\""), "{raw}");
        assert!(raw.contains("\"zed\""), "{raw}");
    }
    assert!(c.contains("\"replace\""), "{c}");
    assert!(m.contains("\"merge\""), "{m}");
    for path in ["c.md", "m.md"] {
        let raw = &entries.iter().find(|e| e.path == path).unwrap().raw;
        assert_eq!(raw["plugin"], "acme", "{raw}");
        assert_eq!(raw["harness"], "zed", "{raw}");
        assert_eq!(raw["state"], "done", "{raw}");
        assert!(
            raw["trust_hash"]
                .as_str()
                .is_some_and(|h| h.starts_with("sha256:")),
            "{raw}"
        );
    }
    let action =
        |path: &str| entries.iter().find(|e| e.path == path).unwrap().raw["action"].clone();
    assert_eq!(action("c.md"), "replace");
    assert_eq!(action("m.md"), "merge");
}

/// > Each entry records: plugin id, harness and trust hash
///
/// The trust hash is the one of the launch that planned the writes: the hash that `plugins trust`
/// recorded for it. The lock of a directory plugin holds no content hash, so a rebuilt and trusted
/// again plugin records the hash of its new approval, never the lock's digest (plugin-protocol.md,
/// section 11.3).
#[test]
fn heavy_a_rebuilt_and_trusted_again_plugin_records_another_trust_hash() {
    let world = World::new();
    let approved = |world: &World| -> Vec<String> {
        slopvac_plugins::trust::TrustStore::open(world.home().join("state/slopvac"))
            .records()
            .unwrap()
            .into_iter()
            .filter(|r| r.name == "acme")
            .map(|r| r.hash)
            .collect()
    };
    let trust_hash = |world: &World| {
        let entries = world.journal();
        let raw = &entries.iter().find(|e| e.path == "c.md").unwrap().raw;
        raw["trust_hash"].as_str().unwrap().to_owned()
    };
    world.plan(&[write("c.md", "1\n")]);
    world.setup(&["--apply"]).assert_ok();
    let before = trust_hash(&world);
    let first = approved(&world);

    fs::write(world.project().join("plugins/acme/notes.txt"), "rebuilt\n").unwrap();
    assert!(
        world.trust_in(&world.project()),
        "the rebuilt plugin is trusted"
    );
    world.plan(&[write("c.md", "2\n")]);
    world.setup(&["--apply"]).assert_ok();
    let after = trust_hash(&world);
    let second: Vec<String> = approved(&world)
        .into_iter()
        .filter(|h| !first.contains(h))
        .collect();

    assert_eq!(
        first,
        std::slice::from_ref(&before),
        "the first run's hash is its approval"
    );
    assert_eq!(
        second,
        std::slice::from_ref(&after),
        "the second run's hash is the new approval"
    );
    assert_ne!(before, after);
    let lock = fs::read_to_string(world.project().join(".slopvac/plugins.lock")).unwrap();
    for hash in [&before, &after] {
        assert!(
            !lock.contains(hash.as_str()),
            "{hash} is in the lock:\n{lock}"
        );
    }
}

/// > records `pending` with both identities
///
/// A stop right after `pending` leaves a `pending` entry that holds the staged file's inode
/// and length, and that file is in the checkout.
#[test]
fn a_pending_entry_holds_the_staged_identity() {
    let world = World::new();
    world.plan(&[write("f.md", "hello\n")]);
    world.setup_hooked(&["--apply"], &Hook::new().stop_at("pending", "f.md"));

    assert_eq!(world.state_of("f.md").as_deref(), Some("pending"));
    let staged = strays(&world, &[]);
    assert_eq!(staged.len(), 1, "{staged:?}");
    let meta = fs::metadata(world.project().join(&staged[0])).unwrap();
    let entry = world
        .journal()
        .into_iter()
        .find(|e| e.path == "f.md")
        .unwrap();
    let text = entry.raw.to_string();
    let name = std::path::Path::new(&staged[0])
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert!(text.contains(&name), "staged name {name} not in {text}");
    assert!(
        text.contains(&std::os::unix::fs::MetadataExt::ino(&meta).to_string()),
        "{text}"
    );
    assert!(text.contains(&meta.len().to_string()), "{text}");
    assert!(!world.exists("f.md"));
    let staged_field = &entry.raw["staged"];
    assert_eq!(staged_field["name"].as_str(), Some(name.as_str()));
    assert_eq!(
        staged_field["inode"].as_u64(),
        Some(std::os::unix::fs::MetadataExt::ino(&meta))
    );
    assert_eq!(
        staged_field["device"].as_u64(),
        Some(std::os::unix::fs::MetadataExt::dev(&meta))
    );
    assert_eq!(staged_field["length"].as_u64(), Some(meta.len()));
    assert_eq!(
        staged_field["sha256"].as_str(),
        Some(sha256_hex(b"hello\n").as_str())
    );
    assert_eq!(entry.raw["before"], Value::Null, "the target was absent");
}

/// > Recovery. The next `--apply` ... first resolves each `pending` entry ... write ... Staged
/// > device, inode and SHA-256 | Committed: mark `done`
///
/// A crash after the rename, before `done`: the next run marks it done without writing it
/// again, and the file is owned, so `--remove` deletes it.
#[test]
fn heavy_a_stop_after_the_rename_is_recovered_as_committed() {
    let world = World::new();
    world.plan(&[write("f.md", "x\n")]);
    world.setup_hooked(&["--apply"], &Hook::new().stop_at("renamed", "f.md"));
    assert_eq!(world.state_of("f.md").as_deref(), Some("pending"));
    let ino = world.identity("f.md");

    world.setup(&["--apply"]).assert_ok();

    assert_eq!(world.state_of("f.md").as_deref(), Some("done"));
    assert_eq!(
        world.identity("f.md"),
        ino,
        "the committed file was written again"
    );
    world.setup(&["--remove"]).assert_ok();
    assert!(!world.exists("f.md"));
}

/// > write, merge or unmerge | The before identity, or absent when it was absent | Not
/// > committed: delete the temporary file when it still holds the staged identity, drop the
/// > entry, validate again
///
/// A crash after `pending` or after the guard: the temporary file is gone and the plan applies.
#[rstest]
#[case("pending")]
#[case("guarded")]
fn heavy_a_stop_before_the_rename_is_recovered_as_not_committed(#[case] point: &str) {
    let world = World::new();
    world.plan(&[write("f.md", "x\n")]);
    world.setup_hooked(&["--apply"], &Hook::new().stop_at(point, "f.md"));
    assert_eq!(world.state_of("f.md").as_deref(), Some("pending"));

    world.setup(&["--apply"]).assert_ok();

    assert_eq!(world.read("f.md"), "x\n");
    assert_eq!(world.state_of("f.md").as_deref(), Some("done"));
    assert_eq!(
        strays(&world, &["f.md"]),
        Vec::<String>::new(),
        "a temporary file is left"
    );
}

/// > Not committed ... with the before identity
///
/// The same for a replacement of an owned file: the old bytes stay until the next run.
#[test]
fn nightly_a_stop_before_the_rename_of_a_replacement_keeps_the_old_bytes_until_resume() {
    let world = World::new();
    world.plan(&[write("f.md", "v1\n")]);
    world.setup(&["--apply"]).assert_ok();
    world.plan(&[write("f.md", "v2\n")]);
    world.setup_hooked(&["--apply"], &Hook::new().stop_at("guarded", "f.md"));
    assert_eq!(world.read("f.md"), "v1\n");

    world.setup(&["--apply"]).assert_ok();

    assert_eq!(world.read("f.md"), "v2\n");
    assert_eq!(world.state_of("f.md").as_deref(), Some("done"));
}

/// > delete the temporary file when it still holds the staged identity
///
/// A temporary file that changed since staging is kept.
#[test]
fn heavy_a_changed_temporary_file_is_not_deleted_by_recovery() {
    let world = World::new();
    world.plan(&[write("f.md", "x\n")]);
    let touch = "for t in $(ls -A | grep -v -e '^f.md$' -e '^slopvac.toml$' -e '^plugins$' -e '^.slopvac$'); do echo changed >> \"$t\"; done\nexit 99";
    world.setup_hooked(&["--apply"], &Hook::new().on("pending", "f.md", touch));

    world.setup(&["--apply"]).assert_ok();

    let left = strays(&world, &["f.md"]);
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(world.read(&left[0]).contains("changed"));
}

/// > write, merge or unmerge | Anything else | Unproven: mark `abandoned`, keep the file,
/// > report `recipe-target-changed`
/// > / A file with identical bytes created by another process after `pending`, which
/// > recovery marks `abandoned`
///
/// A pending entry versus a foreign file with the same bytes and another inode.
#[test]
fn heavy_a_foreign_file_with_identical_bytes_after_pending_is_abandoned_not_adopted() {
    let world = World::new();
    world.plan(&[write("f.md", "x\n")]);
    world.setup_hooked(
        &["--apply"],
        &Hook::new().on("pending", "f.md", "printf 'x\\n' > f.md\nexit 99"),
    );
    assert_eq!(world.state_of("f.md").as_deref(), Some("pending"));
    let foreign = world.identity("f.md");

    let run = world.setup(&["--apply"]);

    run.assert_refused("recipe-target-changed");
    assert_eq!(world.state_of("f.md").as_deref(), Some("abandoned"));
    assert_eq!(world.identity("f.md"), foreign);
    assert_eq!(world.read("f.md"), "x\n");
}

/// > An `abandoned` entry owns nothing and stays in the journal as evidence until `--remove`
/// > reports it once. / ... which recovery marks `abandoned` and `--remove` keeps
///
/// `--remove` keeps the file, and the entry is gone after that run.
#[test]
fn heavy_remove_keeps_an_abandoned_file_and_reports_the_entry_once() {
    let world = World::new();
    world.plan(&[write("f.md", "x\n")]);
    world.setup_hooked(
        &["--apply"],
        &Hook::new().on("pending", "f.md", "printf 'x\\n' > f.md\nexit 99"),
    );
    world.setup(&["--apply"]);
    assert_eq!(world.state_of("f.md").as_deref(), Some("abandoned"));

    world.setup(&["--remove"]);

    assert_eq!(world.read("f.md"), "x\n");
    assert_eq!(world.state_of("f.md"), None);
}

/// > An `abandoned` entry owns nothing
///
/// A later `write` to the path is refused as an existing file.
#[test]
fn nightly_an_abandoned_entry_owns_nothing() {
    let world = World::new();
    world.plan(&[write("f.md", "x\n")]);
    world.setup_hooked(
        &["--apply"],
        &Hook::new().on("pending", "f.md", "printf 'x\\n' > f.md\nexit 99"),
    );
    world.setup(&["--apply"]);

    let run = world.setup(&["--apply"]);

    run.assert_refused("recipe-target-exists");
    assert_eq!(world.read("f.md"), "x\n");
}

/// > Unproven ... Anything else
///
/// A replacement whose target became a third state after `pending` is abandoned too.
#[test]
fn nightly_a_replacement_whose_target_became_a_third_state_is_abandoned() {
    let world = World::new();
    world.plan(&[write("f.md", "v1\n")]);
    world.setup(&["--apply"]).assert_ok();
    world.plan(&[write("f.md", "v2\n")]);
    world.setup_hooked(
        &["--apply"],
        &Hook::new().on("pending", "f.md", "printf 'third\\n' > f.md\nexit 99"),
    );

    let run = world.setup(&["--apply"]);

    run.assert_refused("recipe-target-changed");
    assert_eq!(world.state_of("f.md").as_deref(), Some("abandoned"));
    assert_eq!(world.read("f.md"), "third\n");
}

/// > The next `--apply` or `--remove` first resolves each `pending` entry under the lock.
///
/// `--remove` resolves a pending write first: a committed one is then removed.
#[test]
fn heavy_remove_resolves_a_pending_write_first() {
    let world = World::new();
    world.plan(&[write("f.md", "x\n")]);
    world.setup_hooked(&["--apply"], &Hook::new().stop_at("renamed", "f.md"));

    world.setup(&["--remove"]).assert_ok();

    assert!(!world.exists("f.md"));
    assert_eq!(world.state_of("f.md"), None);
}

/// > a stop after each step of a write ... each followed by the recovery row it names.
///
/// At every point the run can stop at, a second `--apply` ends with the file written, one
/// `done` entry and no temporary file.
#[rstest]
#[case("staged")]
#[case("pending")]
#[case("guarded")]
#[case("renamed")]
#[case("done")]
fn heavy_a_resumed_apply_after_a_stop_at_each_write_step_completes(#[case] point: &str) {
    let world = World::new();
    world.plan(&[write("d/f.md", "x\n")]);
    world.setup_hooked(&["--apply"], &Hook::new().stop_at(point, "d/f.md"));

    world.setup(&["--apply"]).assert_ok();

    assert_eq!(world.read("d/f.md"), "x\n");
    assert_eq!(world.state_of("d/f.md").as_deref(), Some("done"));
    world.setup(&["--remove"]).assert_ok();
    assert!(!world.exists("d/f.md"));
}

/// > remove | The before identity | Not done: run the removal again
/// > remove | Absent | Done: delete the entry, prune owned directories
/// > / a stop after each step of ... a removal
///
/// At every point a removal can stop at, a second `--remove` leaves no file, no entry and no
/// created directory.
#[rstest]
#[case("pending")]
#[case("guarded")]
#[case("unlinked")]
#[case("pruned")]
#[case("deleted")]
fn heavy_a_resumed_remove_after_a_stop_at_each_removal_step_completes(#[case] point: &str) {
    let world = World::new();
    let before = world.tree();
    world.plan(&[write("d/f.md", "x\n")]);
    world.setup(&["--apply"]).assert_ok();
    world.setup_hooked(&["--remove"], &Hook::new().stop_at(point, "d/f.md"));

    world.setup(&["--remove"]).assert_ok();

    assert_eq!(world.tree(), before);
    assert_eq!(world.state_of("d/f.md"), None);
}

/// > remove | Anything else | Unproven: mark `abandoned`, keep the file, report
/// > `recipe-remove-changed`
///
/// The file changed after the removal's `pending` record and the run crashed.
#[test]
fn a_removal_whose_file_became_a_third_state_is_abandoned() {
    let world = World::new();
    world.plan(&[write("f.md", "x\n")]);
    world.setup(&["--apply"]).assert_ok();
    world.setup_hooked(
        &["--remove"],
        &Hook::new().on("pending", "f.md", "printf 'third\\n' > f.md\nexit 99"),
    );

    let run = world.setup(&["--remove"]);

    run.assert_refused("recipe-remove-changed");
    assert_eq!(world.read("f.md"), "third\n");
    assert_eq!(world.state_of("f.md").as_deref(), Some("abandoned"));
}

/// Lead ruling on the review: `--remove` runs the same route preflight as `--apply`, so a recipe
/// that the allowlist no longer lists cannot drive a removal through its journal. The file and
/// its entry stay.
#[test]
fn remove_runs_the_route_preflight() {
    let world = World::new();
    world.plan(&[write("a.md", "a\n")]);
    world.setup(&["--apply"]).assert_ok();
    fs::write(
        world.project().join("slopvac.toml"),
        "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nsource = \"plugins/acme\"\n",
    )
    .unwrap();
    let spawns = world.spawns();

    world
        .setup(&["--remove"])
        .assert_refused("hook-not-allowed");

    assert_eq!(world.read("a.md"), "a\n");
    assert_eq!(world.state_of("a.md").as_deref(), Some("done"));
    assert_eq!(world.spawns(), spawns, "the removal spawned the plugin");
}
