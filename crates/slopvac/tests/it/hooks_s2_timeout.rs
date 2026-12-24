//! Contract tests for the hook timeout (hook wiring design r3, "Timeouts across kinds",
//! section 1 "Failure" and section 5 "Outcomes"). They build the binary with the test-only
//! feature `test-hook-timeout`, which shortens the hook timer, and a plugin that never answers.
//! Run them with `cargo test -p slopvac --features test-hook-timeout --test hooks_s2_timeout`.
#![cfg(all(unix, feature = "test-hook-timeout"))]
#![allow(
    clippy::format_push_string,
    clippy::needless_pass_by_value,
    clippy::cast_possible_truncation,
    clippy::assert_is_empty,
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::hooks_s2_support;

use hooks_s2_support::{FREE, World, config, scorer, tagger};
use serde_json::json;

const DOC: &str = "Plain words and quuxblat.\n";

/// A plugin killed by a timeout is not reused in the run, so a tagger timeout leaves every
/// document without the plugin's tags, in `unchecked` under `plugin-timeout`, and the plugin
/// starts once.
#[test]
fn a_tagger_timeout_leaves_each_document_unchecked_and_the_plugin_is_not_restarted() {
    let world = World::new(
        &[tagger("domain", &["acme-sentinel"])],
        &config("", "[hooks]\ntaggers = [\"acme:domain\"]\n"),
    );
    world.trust();
    world.write("a.md", DOC);
    world.write("b.md", DOC);
    world.script(&json!({"hang_on": "tagger/tag"}));

    let run = world.lint(&["a.md", "b.md"]);

    for path in ["a.md", "b.md"] {
        assert!(
            run.unchecked(path).contains(&"plugin-timeout".to_owned()),
            "{}",
            run.report
        );
        assert!(!run.matched(path, FREE).is_empty(), "still linted");
    }
    assert_eq!(world.spawns(), 1);
    assert_eq!(run.code, Some(2));
}

/// A scorer that times out is `failed`, and the run exits 2.
#[test]
fn a_scorer_timeout_is_failed_and_exits_2() {
    let world = World::new(
        &[scorer("quality")],
        &config("", "[[hooks.scorers]]\nhook = \"acme:quality\"\n"),
    );
    world.trust();
    world.write("doc.md", DOC);
    world.script(&json!({"hang_on": "scorer/score"}));

    let run = world.lint(&["doc.md"]);

    assert_eq!(run.doc("doc.md")["plugin_scores"][0]["status"], "failed");
    assert!(
        run.unchecked("doc.md")
            .contains(&"plugin-timeout".to_owned())
    );
    assert_eq!(run.code, Some(2));
}
