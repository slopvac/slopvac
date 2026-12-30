//! A `plugins sync` that swaps the lock while a `lint` run is under way, after the run checked
//! its routes and preflight: the selected reporter's plugin starts at delivery, so its start
//! compares the lock entry that the preflight checked with the lock on disk and refuses
//! (config.md, section 1.3.5). The swap comes from another plugin of the same run, through the
//! CLI. This case covers the start-time comparison; the handoff of the lock that the catalogue
//! load read to the preflight has its own case, which swaps before the preflight
//! (`rule_catalog/synced/lock_handoff_tests.rs`).
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use std::fs;

use crate::hooks_s4;

use hooks_s4::{MARKETING, Plugin, World, fixer_entry};

const DOC: &str = "# T\n\nIt is effortless.\n";

/// Lock A pins the reporter `acme:html` at `plugins/acme`. Lock B pins another trusted,
/// launchable version of `acme` from `plugins/acme-b`, whose manifest claims the reporter
/// `other` and not `html`, so the route the run checked does not hold for it. The fixer `p2`
/// writes lock B during the lint, as a concurrent `plugins sync` would. The reporter's start
/// compares the lock entry that the run checked with the one on disk and refuses with
/// `plugin-lock-changed`; neither version of `acme` is spawned.
#[cfg(unix)]
#[test]
fn nightly_a_lock_swapped_after_the_catalogue_load_refuses_the_reporter_start_as_changed() {
    let config = format!(
        "[hooks]\nreporters = [\"acme:html\"]\n\n{}",
        fixer_entry("p2:fix", &[MARKETING])
    );
    let world = World::new(
        &[
            Plugin {
                id: "acme",
                hooks: vec![("reporter", "html")],
            },
            Plugin::fixers("p2", &["fix"]),
        ],
        &config,
    );
    world.trust();
    world.write("a.md", DOC);
    let lock_path = world.project().join(".slopvac/plugins.lock");
    let lock_a = fs::read_to_string(&lock_path).unwrap();
    let lock_b = world.second_version("acme", "acme-b", ("html", "other"));
    assert_ne!(lock_a, lock_b);
    world.script(
        "p2",
        &serde_json::json!({
            "fix": { "mutate": { "path": lock_path, "text": lock_b } }
        }),
    );

    let run = world.run(&["lint", "--fix", "--format", "plugin:acme:html", "a.md"]);

    assert_eq!(run.code(), Some(2), "{}", run.stderr());
    assert_eq!(world.spawns("p2"), 1, "the fixer ran and swapped the lock");
    assert_eq!(fs::read_to_string(&lock_path).unwrap(), lock_b);
    assert_eq!(
        world.spawns("acme"),
        0,
        "no version of the reporter started"
    );
    let stderr = run.stderr();
    let codes: Vec<&str> = stderr
        .lines()
        .filter_map(|l| l.strip_prefix("error[")?.split_once(']'))
        .map(|(code, _)| code)
        .collect();
    assert_eq!(codes, ["plugin-lock-changed"], "{stderr}");
    assert_eq!(run.stdout(), "", "the reporter rendered nothing");
}
