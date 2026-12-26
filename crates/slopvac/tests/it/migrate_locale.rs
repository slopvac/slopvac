//! `slopvac migrate` checks `locale.default` against the 3.0 locale set.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use rstest::rstest;
use snapbox::cmd::{Command, cargo_bin};

use crate::isolated_home;
use isolated_home::TestHome;
use std::fs;

fn migrate(config: &str) -> (tempfile::TempDir, snapbox::cmd::OutputAssert) {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join(".slopvac.toml"), config).expect("write");
    let home = TestHome::new().expect("create the private home");
    let assert = home
        .snapbox(Command::new(cargo_bin!("slopvac")))
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env_remove("NO_COLOR")
        .env_remove("FORCE_COLOR")
        .env_remove("CLICOLOR_FORCE")
        // The binary logs to stderr under `SLOPVAC_LOG`, and these tests compare stderr bytes.
        .env_remove("SLOPVAC_LOG")
        .arg("migrate")
        .arg(dir.path())
        .arg("--write")
        .assert();
    (dir, assert)
}

const SECRET_URL: &str = "https://user:s3cret@example.com/x";

/// Tests of row V10 of policies.md section 4 for the locale rows of the mapping table (config.md,
/// section 5.2). The other dispositions are in `crates/slopvac-migrate/tests/it/conformance_v10.rs`.
mod conformance {
    use super::*;

    /// Conformance: V10
    #[rstest]
    #[case::top_level(
        "[locale]\ndefault = \"fr-FR\"\n",
        "error[config-legacy-dropped]: .slopvac.toml:2: `locale.default`: not a 3.0 locale; expected one of en-US, en-GB, und\n"
    )]
    #[case::override_table(
        "[[overrides]]\nfiles = [\"a/**\"]\n\n[overrides.locale]\ndefault = \"de-DE\"\n",
        "error[config-legacy-dropped]: .slopvac.toml:5: `overrides[0].locale.default`: not a 3.0 locale; expected one of en-US, en-GB, und\n"
    )]
    #[case::inline_table(
        "locale = { default = \"fr-FR\" }\n",
        "error[config-legacy-dropped]: .slopvac.toml:1: `locale.default`: not a 3.0 locale; expected one of en-US, en-GB, und\n"
    )]
    #[case::dotted_key(
        "locale.default = \"fr-FR\"\n",
        "error[config-legacy-dropped]: .slopvac.toml:1: `locale.default`: not a 3.0 locale; expected one of en-US, en-GB, und\n"
    )]
    #[case::only_the_invalid_override_is_reported(
        "[[overrides]]\nfiles = [\"a/**\"]\nlocale.default = \"en-GB\"\n\n[[overrides]]\nfiles = [\"b/**\"]\nlocale.default = \"de-DE\"\n",
        "error[config-legacy-dropped]: .slopvac.toml:7: `overrides[1].locale.default`: not a 3.0 locale; expected one of en-US, en-GB, und\n"
    )]
    #[case::both_reported_in_one_run(
        "[locale]\ndefault = \"fr-FR\"\n\n[[overrides]]\nfiles = [\"a/**\"]\n\n[overrides.locale]\ndefault = \"de-DE\"\n",
        "error[config-legacy-dropped]: .slopvac.toml:2: `locale.default`: not a 3.0 locale; expected one of en-US, en-GB, und\n  .slopvac.toml:8: `overrides[0].locale.default`: not a 3.0 locale; expected one of en-US, en-GB, und\n"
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

    /// Conformance: V10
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

    #[test]
    fn a_rejected_value_never_reaches_stderr() {
        let (_dir, assert) = migrate(&format!("[locale]\ndefault = \"{SECRET_URL}\"\n"));
        let out = assert.code(2).get_output().stderr.clone();
        let err = String::from_utf8(out).expect("utf8");
        assert!(!err.contains(SECRET_URL), "{err}");
        assert!(!err.contains("s3cret"), "{err}");
        assert!(err.contains("expected one of en-US, en-GB, und"), "{err}");
    }
}
