//! The eval config (`evals/eval.toml`) gives the vocabulary sweep owner a blocklist, so a
//! 3.x eval run can emit `ste-words.word-outside-controlled-vocabulary`.
//!
//! The positive and control pair below is written for this test. It is not the defect
//! bank's example, and only the blocklisted verbs differ between the two documents.

use std::fs;
use std::path::Path;

use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

const OWNER: &str = "core:ste-words.word-outside-controlled-vocabulary";
const POSITIVE: &str = "# Backups\n\nThe operators commence the backup and then ascertain that the disk has free space.\n";
const CONTROL: &str = "# Backups\n\nThe operators start the backup and then make sure that the disk has free space.\n";

/// The matched text of each finding of the owner rule when `slopvac lint` checks `doc`
/// with a copy of the eval config and its blocklist, as the eval runner stages them.
#[expect(
    clippy::expect_used,
    clippy::panic,
    reason = "test helper: a panic is a failed test"
)]
fn owner_hits(doc: &str) -> Vec<String> {
    let evals = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../evals");
    let dir = tempfile::tempdir().expect("tempdir");
    for name in ["eval.toml", "eval-blocklist.toml"] {
        fs::copy(evals.join(name), dir.path().join(name)).expect("copy the eval config");
    }
    fs::write(dir.path().join("doc.md"), doc).expect("doc");
    let out = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir.path())
        .args([
            "lint",
            "--format",
            "json",
            "--config",
            "eval.toml",
            "doc.md",
        ])
        .output()
        .expect("run");
    // Exit 2 is an incomplete run, so its findings prove nothing.
    assert!(
        matches!(out.status.code(), Some(0 | 1)),
        "a complete run (exit 0 or 1): {out:?}"
    );
    let report: Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("a JSON report ({e}): {out:?}"));
    report["documents"][0]["findings"]
        .as_array()
        .unwrap_or_else(|| panic!("findings: {report}"))
        .iter()
        .filter(|f| f["rule_id"] == OWNER)
        .map(|f| f["matched_text"].as_str().unwrap_or_default().to_owned())
        .collect()
}

#[test]
fn the_eval_config_flags_blocklisted_verbs() {
    assert_eq!(owner_hits(POSITIVE), ["commence", "ascertain"]);
}

#[test]
fn the_eval_config_leaves_the_approved_wording_alone() {
    assert_eq!(owner_hits(CONTROL), Vec::<String>::new());
}
