//! The text of a message does not repeat its code (bead slopvac-8l4.23.141).
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use std::fs;

use assert_cmd::Command;

const MANIFEST: &str = include_str!("../templates/plugin/slopvac-plugin.toml");
/// More than the 2 MiB cap of a rule or category file.
const OVER_CAP: usize = 2 * 1024 * 1024 + 1;

fn slopvac(root: &std::path::Path) -> Command {
    let mut cmd = Command::cargo_bin("slopvac").expect("binary builds");
    cmd.env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("NO_COLOR", "1")
        .env_remove("SLOPVAC_OFFLINE")
        .current_dir(root);
    cmd
}

#[test]
fn a_rules_message_names_its_code_once() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    fs::write(
        root.join("slopvac.toml"),
        "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nsource = \"plugins/acme\"\n",
    )
    .unwrap();
    let plugin = root.join("plugins/acme");
    fs::create_dir_all(plugin.join("categories")).unwrap();
    fs::write(
        plugin.join("slopvac-plugin.toml"),
        MANIFEST.replace("{id}", "acme"),
    )
    .unwrap();
    fs::write(plugin.join("categories/words.json"), " ".repeat(OVER_CAP)).unwrap();

    let out = slopvac(root).arg("validate").output().expect("run");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(2), "{stdout}");
    assert_eq!(
        stdout.lines().next(),
        Some("error[rules-file-too-large]: plugins/acme: file is larger than 2097152 bytes"),
        "{stdout}"
    );
}
