//! `common::private_dir` hands its caller the guard of a directory that goes with the test.
#![allow(missing_docs, reason = "test crate: nothing public to document")]
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

mod common;

use std::path::Path;

#[test]
fn a_private_directory_is_deleted_with_its_guard() {
    let dir = common::private_dir("guard");
    let path = AsRef::<Path>::as_ref(&dir).to_owned();
    std::fs::write(path.join("script"), "#!/bin/sh\n").unwrap();
    assert!(path.join("script").exists());
    drop(dir);
    assert!(!path.exists(), "{} outlived its guard", path.display());
}

#[cfg(unix)]
#[test]
fn the_directory_of_the_wrapped_interpreter_is_deleted_with_its_guard() {
    let (options, dir) = common::wrapped_rst(2);
    let interpreter = options.interpreter.unwrap();
    assert!(interpreter.exists());
    drop(dir);
    assert!(
        !interpreter.exists(),
        "{} outlived its guard",
        interpreter.display()
    );
}
