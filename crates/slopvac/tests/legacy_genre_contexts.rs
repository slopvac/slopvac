//! A legacy style keeps the genre chain from adding settings, but not the contexts that a
//! genre declares (`docs/contract/config.md`, section 1.1). A `[[genres]]` block assigns
//! `sec/**` to `security`, which declares the `security` context and extends `reference`, whose
//! genre file sets `docs-discipline.history-internal-reference` to `warning`.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::fs;

use rstest::rstest;
use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

/// One `docs-discipline.history-internal-reference` finding.
const HISTORY: &str = "# Title\n\nThe retry loop landed in commit 3f9a2c1 after the outage.\n";
const HISTORY_RULE: &str = "core:docs-discipline.history-internal-reference";

/// One `prose-craft.negative-requirement` finding. The `agent-instructions` genre, which
/// `AGENTS.md` takes, turns the rule off.
const NEGATIVE_REQUIREMENT: &str = "You cannot deploy without a token.\n";
const NEGATIVE_REQUIREMENT_RULE: &str = "core:prose-craft.negative-requirement";

/// The lint report of `sec/doc.md` in a project that lists `style` and assigns `sec/**` to
/// the `security` genre.
fn security_document(style: &str) -> Value {
    let config = format!(
        "schema_version = 3\nstyles = [\"{style}\"]\n\n\
         [[genres]]\nfiles = [\"sec/**\"]\ngenre = \"security\"\n"
    );
    let document = linted(&config, "sec/doc.md", HISTORY);
    assert_eq!(document["genre"]["id"], "security", "{document}");
    document
}

/// The lint report of the document `name`, with the text `text`, in a project with `config`.
fn linted(config: &str, name: &str, text: &str) -> Value {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("slopvac.toml"), config).unwrap();
    let path = dir.path().join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, text).unwrap();
    let mut cmd = Command::new(cargo_bin!("slopvac"))
        .current_dir(dir.path())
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
        .args(["lint", "--format", "json", name])
        .output()
        .unwrap();
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    report["documents"][0].clone()
}

/// The severities of the findings of `rule` in `document`.
fn levels<'a>(document: &'a Value, rule: &str) -> Vec<&'a str> {
    document["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["rule_id"] == rule)
        .map(|f| f["severity"].as_str().unwrap())
        .collect()
}

#[rstest]
fn a_legacy_style_keeps_the_contexts_of_the_assigned_genre(
    #[values(
        "core:legacy-strict",
        "core:legacy-normal",
        "core:legacy-relaxed",
        "core:legacy-strict-vocabulary",
        "core:legacy-normal-vocabulary",
        "core:legacy-relaxed-vocabulary"
    )]
    style: &str,
) {
    let document = security_document(style);
    let contexts = document["contexts_seen"].as_array().unwrap();
    assert!(
        contexts.iter().any(|c| c == "security"),
        "{style}: {document}"
    );
}

/// The level of the history rule in each style comes from its 2.x profile:
/// `legacy-strict` sets `docs-discipline` to `error`, `legacy-relaxed` sets the rule `off`.
/// Either differs from the `warning` of the genre file.
#[rstest]
#[case::strict("core:legacy-strict", &["error"])]
#[case::relaxed("core:legacy-relaxed", &[])]
fn a_legacy_style_keeps_the_rules_of_the_assigned_genre_file_from_applying(
    #[case] style: &str,
    #[case] expected: &[&str],
) {
    let document = security_document(style);
    assert_eq!(
        levels(&document, HISTORY_RULE),
        expected,
        "{style}: {document}"
    );
}

/// Each shipped legacy style, listed alone, keeps a rule at its legacy level in a document
/// whose detected genre sets another level for the rule. `plain.md` takes the `consumer`
/// genre, whose file sets the history rule to `warning`. `AGENTS.md` takes
/// `agent-instructions`, whose file turns the negative-requirement rule off.
///
/// The legacy level comes from the 2.x profile of the style: `legacy-strict` sets
/// `docs-discipline` to `error`, `legacy-normal` sets `prose-craft` to `warning`, and
/// `legacy-relaxed` sets the history rule `off`. A vocabulary companion sets no level for the
/// negative-requirement rule, so the rule keeps the `warning` it ships with. The two cases
/// without a style show the level that each genre file gives.
///
/// The `strict`, `normal` and `relaxed` cases are characterisation cases: each of those styles
/// sets a level that already outranks the genre level, so they pass on main too. Only the three
/// vocabulary cases cover the engine's `genre_settings` gate.
#[rstest]
#[case::no_style_history("", "plain.md", HISTORY, HISTORY_RULE, &["warning"])]
#[case::no_style_negative(
    "",
    "AGENTS.md",
    NEGATIVE_REQUIREMENT,
    NEGATIVE_REQUIREMENT_RULE,
    &[]
)]
#[case::strict("core:legacy-strict", "plain.md", HISTORY, HISTORY_RULE, &["error"])]
#[case::normal(
    "core:legacy-normal",
    "AGENTS.md",
    NEGATIVE_REQUIREMENT,
    NEGATIVE_REQUIREMENT_RULE,
    &["warning"]
)]
#[case::relaxed("core:legacy-relaxed", "plain.md", HISTORY, HISTORY_RULE, &[])]
#[case::strict_vocabulary(
    "core:legacy-strict-vocabulary",
    "AGENTS.md",
    NEGATIVE_REQUIREMENT,
    NEGATIVE_REQUIREMENT_RULE,
    &["warning"]
)]
#[case::normal_vocabulary(
    "core:legacy-normal-vocabulary",
    "AGENTS.md",
    NEGATIVE_REQUIREMENT,
    NEGATIVE_REQUIREMENT_RULE,
    &["warning"]
)]
#[case::relaxed_vocabulary(
    "core:legacy-relaxed-vocabulary",
    "AGENTS.md",
    NEGATIVE_REQUIREMENT,
    NEGATIVE_REQUIREMENT_RULE,
    &["warning"]
)]
fn a_legacy_style_listed_alone_keeps_its_level_against_the_detected_genre(
    #[case] style: &str,
    #[case] name: &str,
    #[case] text: &str,
    #[case] rule: &str,
    #[case] expected: &[&str],
) {
    let styles = if style.is_empty() {
        String::new()
    } else {
        format!("styles = [\"{style}\"]\n")
    };
    let document = linted(&format!("schema_version = 3\n{styles}"), name, text);
    assert_eq!(levels(&document, rule), expected, "{style}: {document}");
}
