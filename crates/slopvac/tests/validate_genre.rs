//! `slopvac validate` refuses a front-matter or directive genre that no layer registers, as
//! `lint` does (docs/contract/config.md, section 3; bead slopvac-8l4.23.36). The message names
//! the place and never the genre.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use assert_cmd::Command;
use std::fs;
use std::path::Path;

const SECRET: &str = "zz-secret-genre";

/// A project with an empty v3 config and the document `name` holding `body`.
fn project(name: &str, body: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("slopvac.toml"), "schema_version = 3\n").expect("config");
    fs::write(dir.path().join(name), body).expect("document");
    dir
}

/// Run `slopvac validate <name>` in `root`; the exit code and stdout.
fn validate(root: &Path, name: &str) -> (i32, String) {
    let out = Command::cargo_bin("slopvac")
        .expect("binary builds")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("NO_COLOR", "1")
        .env_remove("SLOPVAC_OFFLINE")
        .current_dir(root)
        .args(["validate", name])
        .output()
        .expect("run");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    (out.status.code().expect("exit code"), stdout)
}

#[test]
fn an_unregistered_front_matter_genre_is_refused() {
    let doc = format!("---\nslopvac:\n  v: 3\n  genre: {SECRET}\n---\n# Title\n");
    let dir = project("a.md", &doc);
    let (code, out) = validate(dir.path(), "a.md");
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("config-invalid-value"), "{out}");
    assert!(out.contains("a.md:4:3"), "{out}");
    assert!(!out.contains(SECRET), "{out}");
}

#[test]
fn an_unregistered_directive_genre_is_refused() {
    let doc = format!("# Title\n\n<!-- slopvac: genre={SECRET} -->\n");
    let dir = project("c.md", &doc);
    let (code, out) = validate(dir.path(), "c.md");
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("config-invalid-value"), "{out}");
    assert!(!out.contains(SECRET), "{out}");
}

#[test]
fn a_registered_genre_passes() {
    let dir = project(
        "b.md",
        "---\nslopvac:\n  v: 3\n  genre: reference\n---\n# Title\n",
    );
    let (code, out) = validate(dir.path(), "b.md");
    assert_eq!(code, 0, "{out}");
}
