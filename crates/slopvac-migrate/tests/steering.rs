//! Migrating a 2.x steering block writes what `slopvac setup` writes.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::fs;
use std::path::Path;

use slopvac_agents::content::{BlockKind, steering_block};
use slopvac_agents::setup;
use slopvac_migrate::{Options, RenameTable, apply, plan};

const V2_BLOCK: &str = "<!-- slopvac:begin -->\n## Slopvac\n\nRun `slopvac prime` before prose.\n<!-- slopvac:end -->\n";

fn migrate(root: &Path) {
    let block = steering_block(BlockKind::Standard);
    let p = plan(root, &RenameTable::bundled(), Options::default(), &block).unwrap();
    let cache = tempfile::tempdir().unwrap();
    apply(root, &p, cache.path()).unwrap();
}

fn setup_opts(root: &Path, harness: &str) -> setup::Options {
    setup::Options {
        harness: Some(harness.into()),
        list: false,
        remove: false,
        check: false,
        root: root.to_owned(),
        block: BlockKind::Standard,
        no_skill: true,
        agent: false,
        reviewer_model: None,
    }
}

#[test]
fn a_2x_block_becomes_the_block_setup_writes() {
    for (file, harness) in [("AGENTS.md", "agents"), ("CLAUDE.md", "claude")] {
        let text = format!("# Rules\n\nBe kind.\n\n{V2_BLOCK}\n## After\n\nKeep this.\n");
        let migrated = tempfile::tempdir().unwrap();
        let reference = tempfile::tempdir().unwrap();
        fs::write(migrated.path().join(file), &text).unwrap();
        fs::write(reference.path().join(file), &text).unwrap();

        migrate(migrated.path());
        setup::execute(&setup_opts(reference.path(), harness)).unwrap();

        let got = fs::read(migrated.path().join(file)).unwrap();
        let want = fs::read(reference.path().join(file)).unwrap();
        assert_eq!(got, want, "{file}");
        let got = String::from_utf8(got).unwrap();
        assert!(got.starts_with("# Rules\n\nBe kind.\n\n"), "{got}");
        assert!(got.ends_with("\n\n## After\n\nKeep this.\n"), "{got}");
    }
}

#[test]
fn migrating_again_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("AGENTS.md"), format!("Intro\n\n{V2_BLOCK}")).unwrap();
    migrate(dir.path());
    let once = fs::read(dir.path().join("AGENTS.md")).unwrap();
    let block = steering_block(BlockKind::Standard);
    let again = plan(
        dir.path(),
        &RenameTable::bundled(),
        Options::default(),
        &block,
    )
    .unwrap();
    assert!(again.is_empty());
    assert_eq!(fs::read(dir.path().join("AGENTS.md")).unwrap(), once);
}

#[test]
fn markers_in_indented_code_are_left_alone() {
    for example in ["    ", "\t"] {
        let dir = tempfile::tempdir().unwrap();
        let text = format!(
            "# Doc\n\nExample:\n\n{example}<!-- slopvac:begin -->\n{example}old\n{example}<!-- slopvac:end -->\n"
        );
        fs::write(dir.path().join("AGENTS.md"), &text).unwrap();
        migrate(dir.path());
        let got = fs::read_to_string(dir.path().join("AGENTS.md")).unwrap();
        assert_eq!(got, text, "{example:?}");
    }
}

/// A fence opened right after `<div>` loses `CommonMark`'s HTML-block protection at the
/// first blank line. The example pair inside it is still documentation.
#[test]
fn a_fence_in_a_div_keeps_its_example_pair_across_a_blank_line() {
    let dir = tempfile::tempdir().unwrap();
    let text = "<div>\n```\n\n<!-- slopvac:begin -->\nold\n<!-- slopvac:end -->\n```\n</div>\n";
    fs::write(dir.path().join("AGENTS.md"), text).unwrap();
    let block = steering_block(BlockKind::Standard);
    let p = plan(
        dir.path(),
        &RenameTable::bundled(),
        Options::default(),
        &block,
    )
    .unwrap();
    assert!(p.is_empty());
    migrate(dir.path());
    assert_eq!(
        fs::read(dir.path().join("AGENTS.md")).unwrap(),
        text.as_bytes()
    );
}

/// Same input as `slopvac-agents` `tests/setup.rs`, where setup refuses. Migrate skips
/// the whole indented block, so it rewrites the real pair and keeps the example.
#[test]
fn an_indented_example_begin_marker_before_a_real_pair_is_rewritten() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("CLAUDE.md");
    let original = "Example:\n\n    <!-- slopvac:begin -->\n\n<!-- slopvac:begin -->\nold\n<!-- slopvac:end -->\n";
    fs::write(&file, original).unwrap();
    migrate(dir.path());
    let got = fs::read_to_string(&file).unwrap();
    assert!(
        got.starts_with("Example:\n\n    <!-- slopvac:begin -->\n\n<!-- slopvac:begin -->\n"),
        "{got}"
    );
    assert!(!got.contains("\nold\n"), "{got}");
}
