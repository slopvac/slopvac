//! `slopvac migrate` checks `locale.default` against the 3.0 locale set.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use rstest::rstest;
use snapbox::cmd::{Command, cargo_bin};
use std::fs;

fn migrate(config: &str) -> (tempfile::TempDir, snapbox::cmd::OutputAssert) {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join(".slopvac.toml"), config).expect("write");
    let assert = Command::new(cargo_bin!("slopvac"))
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env_remove("NO_COLOR")
        .env_remove("FORCE_COLOR")
        .env_remove("CLICOLOR_FORCE")
        .arg("migrate")
        .arg(dir.path())
        .arg("--write")
        .assert();
    (dir, assert)
}

#[rstest]
#[case::top_level(
    "[locale]\ndefault = \"fr-FR\"\n",
    "error[config-legacy-dropped]: .slopvac.toml:2: `locale.default`: `fr-FR` is not a 3.0 locale; expected one of en-US, en-GB, und\n"
)]
#[case::override_table(
    "[[overrides]]\nfiles = [\"a/**\"]\n\n[overrides.locale]\ndefault = \"de-DE\"\n",
    "error[config-legacy-dropped]: .slopvac.toml:5: `overrides[0].locale.default`: `de-DE` is not a 3.0 locale; expected one of en-US, en-GB, und\n"
)]
#[case::both_reported_in_one_run(
    "[locale]\ndefault = \"fr-FR\"\n\n[[overrides]]\nfiles = [\"a/**\"]\n\n[overrides.locale]\ndefault = \"de-DE\"\n",
    "error[config-legacy-dropped]: .slopvac.toml:2: `locale.default`: `fr-FR` is not a 3.0 locale; expected one of en-US, en-GB, und\n  .slopvac.toml:8: `overrides[0].locale.default`: `de-DE` is not a 3.0 locale; expected one of en-US, en-GB, und\n"
)]
fn an_unsupported_locale_stops_the_migration_with_a_located_error(
    #[case] config: &str,
    #[case] stderr: &str,
) {
    let (dir, assert) = migrate(config);
    assert.code(2).stderr_eq(stderr);
    assert_eq!(
        fs::read_to_string(dir.path().join(".slopvac.toml")).expect("read"),
        config
    );
    assert!(!dir.path().join("slopvac.toml").exists());
}

#[rstest]
#[case::en_us("en-US")]
#[case::en_gb("en-GB")]
#[case::und("und")]
fn a_supported_locale_still_migrates(#[case] locale: &str) {
    let (dir, assert) = migrate(&format!("[locale]\ndefault = \"{locale}\"\n"));
    assert.code(0);
    let out = fs::read_to_string(dir.path().join("slopvac.toml")).expect("migrated config");
    assert!(out.contains(&format!("locale = \"{locale}\"")), "{out}");
}
