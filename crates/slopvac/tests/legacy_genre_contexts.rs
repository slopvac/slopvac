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

/// The lint report of `sec/doc.md` in a project that lists `style` and assigns `sec/**` to
/// the `security` genre.
fn security_document(style: &str) -> Value {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("slopvac.toml"),
        format!(
            "schema_version = 3\nstyles = [\"{style}\"]\n\n\
             [[genres]]\nfiles = [\"sec/**\"]\ngenre = \"security\"\n"
        ),
    )
    .unwrap();
    fs::create_dir_all(dir.path().join("sec")).unwrap();
    fs::write(dir.path().join("sec/doc.md"), HISTORY).unwrap();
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
        .args(["lint", "--format", "json", "sec/doc.md"])
        .output()
        .unwrap();
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let document = report["documents"][0].clone();
    assert_eq!(document["genre"]["id"], "security", "{report}");
    document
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
    let levels: Vec<&str> = document["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["rule_id"] == HISTORY_RULE)
        .map(|f| f["severity"].as_str().unwrap())
        .collect();
    assert_eq!(levels, expected, "{style}: {document}");
}
