//! `slopvac validate` checks the contents of the files the config names: the terms files and
//! blocklists of `[terms]`, and the manifest of each `[[plugins]]` entry with a path source
//! (bead slopvac-8l4.4.12). An invalid file is a problem and exits 1; a file that cannot be
//! read makes the check incomplete and exits 2.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use assert_cmd::Command;
use std::fs;
use std::path::Path;

const TERMS_FILE: &str =
    "schema_version = 3\n\n[[terms]]\nterm = \"Zorblax\"\nkind = \"product\"\n";
const BLOCKLIST: &str = "schema_version = 3\n\n[[entries]]\nword = \"synergize\"\npos = \"verb\"\nreason = \"Business jargon.\"\n";
const MANIFEST: &str = include_str!("../templates/plugin/slopvac-plugin.toml");
const CATEGORY: &str = include_str!("../templates/plugin/category.json");
const CONFIG: &str = "schema_version = 3\n\n[terms]\nfiles = [\"terms.toml\"]\nblocklists = [\"block.toml\"]\n\n[[plugins]]\nid = \"acme\"\nsource = \"plugins/acme\"\n";

/// A project whose config names `terms.toml`, `block.toml` and the path-source plugin
/// `plugins/acme`, all valid.
fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    fs::write(root.join("slopvac.toml"), CONFIG).expect("config");
    fs::write(root.join("terms.toml"), TERMS_FILE).expect("terms");
    fs::write(root.join("block.toml"), BLOCKLIST).expect("blocklist");
    let plugin = root.join("plugins/acme");
    fs::create_dir_all(plugin.join("categories")).expect("plugin dirs");
    fs::write(
        plugin.join("slopvac-plugin.toml"),
        MANIFEST.replace("{id}", "acme"),
    )
    .expect("manifest");
    fs::write(plugin.join("categories/words.json"), CATEGORY).expect("category");
    dir
}

/// Run `slopvac validate` in `root`; the exit code and stdout.
fn validate(root: &Path) -> (i32, String) {
    let out = Command::cargo_bin("slopvac")
        .expect("binary builds")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("NO_COLOR", "1")
        .env_remove("SLOPVAC_OFFLINE")
        .current_dir(root)
        .arg("validate")
        .output()
        .expect("run");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    (out.status.code().expect("exit code"), stdout)
}

/// No line of `out` names the directory the project lives in (policies.md, 1.7).
fn assert_no_project_dir(dir: &tempfile::TempDir, out: &str) {
    let name = dir.path().file_name().unwrap().to_string_lossy();
    assert!(!out.contains(name.as_ref()), "{out}");
}

#[test]
fn validate_passes_a_project_whose_named_files_are_valid() {
    let dir = project();
    let (code, out) = validate(dir.path());
    assert_eq!(code, 0, "{out}");
    // Only the config file counts as checked: the files it names are part of its check.
    assert!(out.contains("checked 1 file(s): 0 problem(s)"), "{out}");
}

#[test]
fn validate_reports_a_blocklist_with_invalid_content_and_exits_1() {
    let dir = project();
    fs::write(
        dir.path().join("block.toml"),
        "schema_version = 3\n\n[[entries]]\nword = \"x\"\npos = \"Noun\"\n",
    )
    .unwrap();
    let (code, out) = validate(dir.path());
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("error[terms-invalid]"), "{out}");
    assert!(out.contains("block.toml"), "{out}");
    assert!(out.contains("1 problem(s)"), "{out}");
    assert_no_project_dir(&dir, &out);
}

#[test]
fn validate_reports_a_terms_file_with_invalid_content_and_exits_1() {
    let dir = project();
    fs::write(
        dir.path().join("terms.toml"),
        "schema_version = 3\n\n[[terms]]\nkind = \"product\"\n",
    )
    .unwrap();
    let (code, out) = validate(dir.path());
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("error[terms-invalid]"), "{out}");
    assert!(out.contains("terms.toml"), "{out}");
    assert!(out.contains("1 problem(s)"), "{out}");
    assert_no_project_dir(&dir, &out);
}

#[test]
fn validate_reports_a_path_source_plugin_with_an_invalid_manifest_and_exits_1() {
    let dir = project();
    let manifest = dir.path().join("plugins/acme/slopvac-plugin.toml");
    let text = fs::read_to_string(&manifest).unwrap();
    fs::write(&manifest, text.replace("version = \"0.1.0\"\n", "")).unwrap();
    let (code, out) = validate(dir.path());
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("error[plugin-loader-manifest-invalid]"),
        "{out}"
    );
    assert!(out.contains("plugins/acme"), "{out}");
    assert!(out.contains("1 problem(s)"), "{out}");
    assert_no_project_dir(&dir, &out);
}

#[test]
fn a_missing_terms_file_is_reported_once() {
    let dir = project();
    fs::remove_file(dir.path().join("terms.toml")).unwrap();
    let (code, out) = validate(dir.path());
    assert_eq!(code, 1, "{out}");
    assert_eq!(out.matches("terms.toml").count(), 1, "{out}");
    assert!(out.contains("1 problem(s)"), "{out}");
}

#[cfg(unix)]
#[test]
fn an_unreadable_terms_file_makes_the_check_incomplete() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = project();
    let path = dir.path().join("terms.toml");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    // A user who reads every file, such as root, cannot make it unreadable.
    if fs::read(&path).is_ok() {
        return;
    }
    let (code, out) = validate(dir.path());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("error[terms-invalid]"), "{out}");
    assert!(out.contains("terms.toml"), "{out}");
    assert_no_project_dir(&dir, &out);
}
