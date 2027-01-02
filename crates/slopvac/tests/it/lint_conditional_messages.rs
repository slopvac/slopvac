//! The messages of two shape-matching rules name what matched and give conditional advice:
//! neither matcher can tell a step from a requirement, or an unclear referent from a named one.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

#[test]
fn a_requirement_and_a_named_referent_get_neutral_lead_ins() {
    let dir = tempfile::tempdir().expect("tempdir");
    // Both rules run under the legacy style; the obligation rule is off by default.
    std::fs::write(
        dir.path().join("slopvac.toml"),
        "schema_version = 3\nprofile = \"strict\"\nstyles = [\"core:legacy-strict\"]\n",
    )
    .expect("config");
    let out = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir.path())
        .args(["lint", "--format", "json", "--stdin"])
        .stdin(
            "The pump must stop at 90 degrees.\n\n\
             The retry limit and the timeout are configured here. These are the defaults.\n",
        )
        .output()
        .expect("run");
    let report: Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("a JSON report ({e}): {out:?}"));
    let findings = report["documents"][0]["findings"]
        .as_array()
        .expect("findings");
    let messages = |rule: &str| -> Vec<&str> {
        findings
            .iter()
            .filter(|f| f["rule_id"] == rule)
            .map(|f| f["message"].as_str().expect("message"))
            .collect()
    };
    assert_eq!(
        messages("core:ste-procedural.instruction-not-imperative"),
        [
            "modal or obligation wording: The pump must -- if this is a step the reader takes, write it as a command"
        ],
        "{report}"
    );
    assert_eq!(
        messages("core:prose-craft.unclear-antecedent"),
        [
            "demonstrative before a verb: These are -- the reader may have to guess what it points at. If so, add the noun after it."
        ],
        "{report}"
    );
}
