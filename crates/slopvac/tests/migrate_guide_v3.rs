//! The migration guide says what `slopvac migrate` prints for a 3.0 config.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use snapbox::cmd::{Command, cargo_bin};
use std::fs;

const NOTHING: &str = "Nothing to migrate.";

#[test]
fn the_guide_states_what_migrate_prints_for_a_schema_version_3_config() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("slopvac.toml"), "schema_version = 3\n").expect("write");
    let cache = tempfile::tempdir().expect("cache tempdir");
    Command::new(cargo_bin!("slopvac"))
        .env("SLOPVAC_CACHE_DIR", cache.path())
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .arg("migrate")
        .arg(dir.path())
        .assert()
        .success()
        .stdout_eq(format!("{NOTHING}\n"));
    let guide = slopvac_migrate::guide_doc();
    assert!(
        guide.contains(&format!("`schema_version = 3` alone prints `{NOTHING}`")),
        "the guide does not quote the printed message"
    );
    assert!(
        !guide.to_lowercase().contains("already migrated"),
        "the CLI never says `already migrated` for this case"
    );
}
