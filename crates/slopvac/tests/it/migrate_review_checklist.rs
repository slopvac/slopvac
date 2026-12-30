//! Contract test M6 (`docs/contract/profiles.md`, section 5): under the config that `slopvac
//! migrate --preserve-behavior` writes for each 2.x profile, the review checklist that
//! `slopvac rules --kind judgement --genre <genre>` selects for each 2.x genre equals the one
//! that 2.x selected.
//!
//! The 2.x side is what 2.x itself printed for `slopvac rules --kind judgement --genre
//! <genre> --profile <profile> --format json`.
//! `crates/slopvac-migrate/tests/fixtures/generate.py` captures it in
//! `crates/slopvac-migrate/tests/fixtures/preserve/checklist-2x.json`, and
//! `tests/contract/test_migrate_fixtures.py` fails when the capture is stale. A rule is on the
//! 2.x checklist unless its tier is `excluded`, because the md form of that command drops such
//! a rule. The 3.0 side runs the built binary on the migrated project, and a rule is on its
//! checklist when `--format md` prints its heading; the test also checks that this equals the
//! rules of `--format json` whose effective severity is not `off`. 2.x selected nothing for a
//! genre that only 3.0 has, so this test compares the genres that 2.x had.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use pulldown_cmark::{Event, HeadingLevel, Parser, Tag, TagEnd};
use serde_json::Value;
use slopvac_migrate::{Options, RenameTable, plan};
use snapbox::cmd::{Command, cargo_bin};

use crate::isolated_home;
use isolated_home::TestHome;

/// The 2.x capture: the rules of each genre's checklist at each profile, with their tier.
fn capture() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../slopvac-migrate/tests/fixtures/preserve/checklist-2x.json");
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

/// A project as `slopvac migrate --preserve-behavior` leaves it for a 2.x config that sets
/// `profile`.
fn migrated(profile: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("slopvac.toml"),
        format!("schema_version = 2\nprofile = \"{profile}\"\n"),
    )
    .unwrap();
    let options = Options {
        preserve_behavior: true,
    };
    let plan = plan(dir.path(), &RenameTable::bundled(), options, "").unwrap();
    for (path, text) in plan.overlay(dir.path()) {
        fs::write(path, text).unwrap();
    }
    dir
}

/// Run `slopvac rules --kind judgement --genre <genre> --format <format>` in `root`.
fn rules_output(root: &Path, genre: &str, format: &str) -> std::io::Result<Vec<u8>> {
    let home = TestHome::new()?;
    let mut cmd = home
        .snapbox(Command::new(cargo_bin!("slopvac")))
        .current_dir(root)
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("NO_COLOR", "1");
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
    ] {
        cmd = cmd.env_remove(var);
    }
    let output = cmd
        .args(["rules", "--kind", "judgement", "--genre", genre])
        .args(["--format", format])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "rules --genre {genre}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(output.stdout)
}

/// The rule ids that `md` presents as level-three headings of the form `` ### `id`: title ``.
/// A line that only looks like such a heading, inside a fenced block for example, is body text
/// and does not count.
fn rule_ids(md: &str) -> BTreeSet<String> {
    let mut ids = BTreeSet::new();
    let mut in_heading = false;
    let mut id: Option<String> = None;
    for event in Parser::new(md) {
        match event {
            Event::Start(Tag::Heading {
                level: HeadingLevel::H3,
                ..
            }) => {
                in_heading = true;
                id = None;
            }
            Event::Code(code) if in_heading && id.is_none() => id = Some(code.into_string()),
            Event::Text(text) if in_heading && id.is_some() && text.starts_with(':') => {
                ids.extend(id.take());
            }
            Event::End(TagEnd::Heading(_)) => in_heading = false,
            _ => {}
        }
    }
    ids
}

/// The rules on the md checklist of `genre`, run in `root`: the md form is what an agent
/// reads, so this parses its level-three rule headings instead of rebuilding the list.
fn checklist_3x(root: &Path, genre: &str) -> BTreeSet<String> {
    rule_ids(&String::from_utf8(rules_output(root, genre, "md").unwrap()).unwrap())
}

#[test]
fn a_rule_heading_inside_a_fenced_block_is_not_a_rule_heading() {
    let md = "### `real-rule`: Real\n\nBody.\n\n```\n### `fenced-rule`: Fenced\n```\n\n#### `deeper`: Deeper\n";
    assert_eq!(rule_ids(md), BTreeSet::from(["real-rule".to_owned()]),);
    // An unclosed fence turns every later heading into code.
    let unclosed = "### `first`: First\n\n```\ntext\n\n### `last`: Last\n";
    assert_eq!(rule_ids(unclosed), BTreeSet::from(["first".to_owned()]));
}

/// The rules whose effective severity is not `off`, from the json form: the md checklist
/// must hold exactly these.
fn listed_3x(root: &Path, genre: &str) -> BTreeSet<String> {
    let listing: Value =
        serde_json::from_slice(&rules_output(root, genre, "json").unwrap()).unwrap();
    listing["rules"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["effective_severity"] != "off")
        .map(|r| r["id"].as_str().unwrap().to_owned())
        .collect()
}

/// The judgement rules of the diagram plugin, which 3.0 added and ships on.
const DIAGRAM_JUDGEMENT: [&str; 3] = [
    "core:diagram.note-needed",
    "core:diagram.over-explained",
    "core:diagram.prose-restates",
];

/// A fresh 3.x config puts the diagram judgement rules on the `consumer` checklist. The legacy
/// styles turn them off one by one, so the migrated checklists below stay the 2.x ones.
#[test]
fn a_fresh_config_puts_the_diagram_judgement_rules_on_the_consumer_checklist() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("slopvac.toml"), "schema_version = 3\n").unwrap();
    let got = checklist_3x(dir.path(), "consumer");
    let missing: Vec<&str> = DIAGRAM_JUDGEMENT
        .into_iter()
        .filter(|id| !got.contains(*id))
        .collect();
    assert_eq!(missing, Vec::<&str>::new(), "{got:?}");
}

#[test]
fn nightly_each_genre_selects_the_2x_review_checklist_under_each_migrated_profile() {
    let capture = capture();
    let renames = RenameTable::bundled();
    let selection = capture["selection"].as_object().unwrap();
    assert_eq!(
        selection.keys().collect::<Vec<_>>(),
        ["normal", "relaxed", "strict"]
    );
    let mut wrong = Vec::new();
    let mut compared = 0;
    for (profile, genres) in selection {
        let project = migrated(profile);
        for (genre, rules) in genres.as_object().unwrap() {
            let want: BTreeSet<String> = rules
                .as_array()
                .unwrap()
                .iter()
                .filter(|r| r["tier"] != "excluded")
                .filter_map(|r| renames.rule(r["rule_id"].as_str().unwrap()))
                .collect();
            let got = checklist_3x(project.path(), genre);
            assert_eq!(
                got,
                listed_3x(project.path(), genre),
                "{profile} {genre}: the md checklist differs from the json listing"
            );
            compared += want.len();
            if got != want {
                wrong.push(format!(
                    "{profile} {genre}: only 3.0 {:?}, only 2.x {:?}",
                    got.difference(&want).collect::<Vec<_>>(),
                    want.difference(&got).collect::<Vec<_>>()
                ));
            }
        }
    }
    assert!(compared > 0, "no 2.x checklist holds a rule");
    assert!(
        wrong.is_empty(),
        "{} differences:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}
