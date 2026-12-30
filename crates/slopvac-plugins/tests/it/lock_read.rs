//! Reading the lock of a project reports each failure as its own variant with its own code.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::error::Error as _;
use std::fs;

use slopvac_plugins::lock::{LockReadError, read_project_lock};

fn project_with_lock(text: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join(".slopvac")).unwrap();
    fs::write(dir.path().join(".slopvac/plugins.lock"), text).unwrap();
    dir
}

#[test]
fn a_missing_lock_that_is_required_is_unreadable() {
    let dir = tempfile::tempdir().unwrap();

    let err = read_project_lock(dir.path(), true).unwrap_err();

    assert!(matches!(err, LockReadError::Unreadable(_)), "{err:?}");
    assert_eq!(err.code(), "plugins-lock-unreadable");
}

#[test]
fn a_missing_lock_that_is_not_required_is_empty() {
    let dir = tempfile::tempdir().unwrap();

    let lock = read_project_lock(dir.path(), false).unwrap();

    assert_eq!(lock.plugins().len(), 0);
}

#[test]
fn a_file_that_is_not_a_lock_is_invalid_and_its_text_names_no_path() {
    let dir = project_with_lock("this is [[[ not a lock\n");

    let err = read_project_lock(dir.path(), true).unwrap_err();

    assert!(matches!(err, LockReadError::Invalid(_)), "{err:?}");
    assert_eq!(err.code(), "plugins-lock-invalid");
    let text = err.to_string();
    assert!(!text.contains(dir.path().to_str().unwrap()), "{text}");
}

/// The lock is project text: a key id in it that is not 16 uppercase hex digits is refused by the
/// project lock read, and nothing in the error chain holds the key id or a control character.
#[test]
fn a_lock_key_id_with_control_characters_is_invalid_and_no_error_text_holds_it() {
    let dir = project_with_lock(
        "schema_version = 3\n[[plugins]]\nid = \"rulepack\"\nkind = \"data\"\n\
         version = \"1.0.0\"\nslopvac_api = 1\n\
         source = \"oci://registry.example/acme/rulepack:1.0.0\"\n\
         digest = \"sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\"\n\
         [plugins.signature]\nkey_id = \"ZQ\\u001b]8;;x\\u0007KEYMARK\"\n\
         not_before = \"2026-11-01T00:00:00Z\"\n",
    );

    let err = read_project_lock(dir.path(), true).unwrap_err();

    assert!(matches!(err, LockReadError::Invalid(_)), "{err:?}");
    assert_eq!(err.code(), "plugins-lock-invalid");
    let mut texts = vec![err.to_string(), format!("{err:?}"), format!("{err:#?}")];
    let mut next = err.source();
    while let Some(e) = next {
        texts.push(e.to_string());
        texts.push(format!("{e:?}"));
        next = e.source();
    }
    for text in texts {
        assert!(
            !text.chars().any(|c| c.is_control() && c != '\n'),
            "{text:?}"
        );
        assert!(!text.contains("KEYMARK"), "{text:?}");
        assert!(!text.contains("ZQ"), "{text:?}");
    }
}
