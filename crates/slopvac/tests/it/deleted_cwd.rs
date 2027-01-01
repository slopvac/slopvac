//! A run whose working directory was removed reads no config, and its `config-io` message
//! names that directory once, redacted, instead of redacting the gap between every character
//! (policies.md, section 1.7).
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::isolated_home::TestHome;
use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};
use std::time::Duration;

#[test]
fn a_removed_working_directory_gives_a_config_io_message_with_one_redacted_path() {
    let home = TestHome::new().unwrap();
    let gone = home.path().join("gone");
    std::fs::create_dir(&gone).unwrap();
    // A process cannot start in a directory that does not exist, so a shell starts in it,
    // removes it and then runs the binary there.
    let cmd = Command::new("/bin/sh")
        .args([
            "-c",
            r#"rmdir "$PWD" && exec "$0" plugins list --format json"#,
        ])
        .arg(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env_remove("SLOPVAC_LOG")
        .current_dir(&gone)
        .timeout(Duration::from_secs(60));
    let assert = home.snapbox(cmd).assert().code(2);
    let report: Value = serde_json::from_slice(&assert.get_output().stdout).unwrap();
    let error = &report["error"];
    assert_eq!(error["code"], "config-io", "{report}");
    let message = error["message"].as_str().unwrap();
    assert_eq!(message.matches("<external>").count(), 1, "{message}");
}
