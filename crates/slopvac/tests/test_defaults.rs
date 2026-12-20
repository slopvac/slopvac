//! The shared test environment keeps every spawned binary away from the update fetcher.

#[test]
fn test_processes_inherit_the_update_check_opt_out() {
    // `.cargo/config.toml` sets this for `cargo test` and `cargo nextest`, so a binary-running
    // test that spawns `slopvac` without its own opt-out never reaches the update fetcher.
    assert_eq!(
        std::env::var("SLOPVAC_NO_UPDATE_CHECK").as_deref(),
        Ok("1"),
        "the test environment must default SLOPVAC_NO_UPDATE_CHECK to 1"
    );
}
