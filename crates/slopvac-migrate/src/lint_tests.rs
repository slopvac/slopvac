//! [`read_above`] reads the config above the migration root without ever blocking.

use slopvac_fs::fork_fence::FencedCommand as _;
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
        .status_fenced()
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

/// The comparison's lookup for one document ends after the home directory, as lint's does:
/// a config above the home directory never covers a document below it, the settings of such
/// a document come from the home directory and not from the migration root, and the home
/// directory's own config still covers it.
#[test]
fn the_per_document_lookup_ends_after_the_home_directory() {
    let base = Path::new("/t");
    let home = Path::new("/t/home");
    let doc = Path::new("/t/home/project/doc.md");
    let configs = |dirs: &[&str]| -> HashMap<PathBuf, String> {
        dirs.iter()
            .map(|d| (Path::new(d).join(CONFIG_NAME), String::new()))
            .collect()
    };
    // A config above the home directory does not cover the document, and the lookup ended
    // there, so no config above the root applies either.
    let above = configs(&["/t"]);
    assert_eq!(nearest_config(base, doc, Some(home), &above), None);
    assert!(capped_by_home(doc, base, Some(home)));
    assert_eq!(uncovered_dir(base, doc, Some(home)), home);
    // The home directory's own config covers it.
    let own = configs(&["/t", "/t/home"]);
    assert_eq!(
        nearest_config(base, doc, Some(home), &own),
        Some(home.to_owned())
    );
    // With no ceiling the config above applies, and the settings come from the root.
    assert_eq!(
        nearest_config(base, doc, None, &above),
        Some(base.to_owned())
    );
    assert!(!capped_by_home(doc, base, None));
    assert_eq!(uncovered_dir(base, doc, None), base);
    // A home directory above the root caps no lookup below it.
    assert!(!capped_by_home(doc, base, Some(Path::new("/"))));
}
