//! [`read_above`] reads the config above the migration root without ever blocking.

use std::sync::mpsc;
use std::time::Duration;

use super::*;

/// A config above the root that is a FIFO by the time it is read is refused as not a
/// regular file, under the registry's `migrate-unsafe-path`, instead of a read that blocks
/// until a writer opens the pipe.
///
/// The test calls the private [`read_above`] because the swap must land between the search
/// that saw a regular file and the read, a window that a run of the CLI cannot time.
#[test]
fn a_config_above_swapped_for_a_fifo_is_refused_not_read() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("project");
    std::fs::create_dir(&base).unwrap();
    let config = dir.path().join(CONFIG_NAME);
    let made = std::process::Command::new("mkfifo")
        .arg(&config)
        .status()
        .unwrap();
    assert!(made.success());
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut budget = Budget::new(Limits::default());
        let _ = tx.send(read_above(&config, &base, &mut budget));
    });
    let result = rx
        .recv_timeout(Duration::from_secs(20))
        .expect("the read must not hang on a FIFO");
    let error = result.expect_err("the FIFO is refused");
    assert_eq!(error.code(), "migrate-unsafe-path");
    assert!(
        error.to_string().contains("is not a regular file"),
        "{error}"
    );
}

/// A config above the root that is a symlink by the time it is read is not followed. It stops
/// the comparison with the symlink refusal that `docs/contract/config.md`, section 5, names:
/// `migrate-lint-failed`, with a message that names the link. Like the FIFO case, the swap
/// lands between the search and the read, so the test calls [`read_above`] directly.
#[cfg(unix)]
#[test]
fn a_config_above_swapped_for_a_symlink_is_refused_as_a_config_symlink() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("project");
    std::fs::create_dir(&base).unwrap();
    let target = dir.path().join("real.toml");
    std::fs::write(&target, "schema_version = 3\n").unwrap();
    let config = dir.path().join(CONFIG_NAME);
    std::os::unix::fs::symlink(&target, &config).unwrap();
    let mut budget = Budget::new(Limits::default());

    let error = read_above(&config, &base, &mut budget).expect_err("the link is not followed");

    assert_eq!(error.code(), "migrate-lint-failed");
    assert_eq!(
        error.to_string(),
        crate::messages::config_symlink("<external>/slopvac.toml").to_string()
    );
}
