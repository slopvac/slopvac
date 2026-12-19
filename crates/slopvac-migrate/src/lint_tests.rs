//! [`read_above`] reads the config above the migration root without ever blocking.

use std::sync::mpsc;
use std::time::Duration;

use super::*;

/// A config above the root that is a FIFO by the time it is read is refused as not a
/// regular file, under the registry's `migrate-unsafe-path`, instead of a read that blocks
/// until a writer opens the pipe.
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
