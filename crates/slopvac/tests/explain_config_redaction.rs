//! The redactions `slopvac lint --explain-config` applies to values, in both forms, and the
//! redaction of the notice of a refused `lint --format json` run (`docs/contract/config.md`
//! section 1.4.1).
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::fs;
use std::path::Path;

use rstest::rstest;
use serde_json::{Value, json};
use snapbox::cmd::{Command, cargo_bin};

fn slopvac(dir: &Path) -> Command {
    let mut cmd = Command::new(cargo_bin!("slopvac"));
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
    ] {
        cmd = cmd.env_remove(var);
    }
    cmd.env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir)
}

/// A temp project with `slopvac.toml` set to `config` and an `a.md`.
fn project_with(config: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("slopvac.toml"), config).expect("write config");
    fs::write(dir.path().join("a.md"), "# Title\n\nText.\n").expect("write document");
    dir
}

/// The stdout of `lint --explain-config` with `args`, after an exit 0.
fn explain(dir: &Path, args: &[&str]) -> String {
    let assert = slopvac(dir)
        .args(["lint", "--explain-config"])
        .args(args)
        .assert()
        .code(0);
    String::from_utf8_lossy(&assert.get_output().stdout).into_owned()
}

/// The entry for `key` among the settings of the one input of `doc`.
fn setting<'a>(doc: &'a Value, key: &str) -> &'a Value {
    doc["inputs"][0]["settings"]
        .as_array()
        .expect("a `settings` list")
        .iter()
        .find(|s| s["key"] == json!(key))
        .unwrap_or_else(|| panic!("no `{key}` setting in {doc}"))
}

/// A project whose path-valued settings name files under the config root, outside it with an
/// absolute path, and outside it with `..`. An extended config in `base/` names a file
/// relative to itself, and the project value replaces it.
fn path_project() -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().canonicalize().expect("canonical root");
    let inside = root.join("lists/in.toml");
    let config = format!(
        "schema_version = 3\nextends = [\"base/base.toml\"]\n[terms]\nfiles = [\"/etc/OUTSIDE-DIR/abs.toml\", \"../CLIMB-DIR/up.toml\", \"sub/t.toml\", \"{}\"]\nblocklists = [\"/etc/OUTSIDE-DIR/block.toml\"]\n",
        inside.display(),
    );
    fs::write(root.join("slopvac.toml"), config).expect("write config");
    fs::create_dir(root.join("base")).expect("base dir");
    fs::write(
        root.join("base/base.toml"),
        "schema_version = 3\n[terms]\nfiles = [\"t.toml\"]\n",
    )
    .expect("write base");
    fs::write(root.join("a.md"), "# Title\n\nText.\n").expect("write document");
    let shown_root = root.display().to_string();
    (dir, shown_root)
}

#[test]
fn a_path_setting_shows_relative_to_the_config_root_or_as_external_with_json() {
    let (dir, root) = path_project();
    let doc: Value = serde_json::from_str(&explain(dir.path(), &["--format", "json", "a.md"]))
        .expect("stdout is one JSON document");
    let files = setting(&doc, "terms.files");
    assert_eq!(
        files["value"],
        json!([
            "<external>/abs.toml",
            "<external>/up.toml",
            "sub/t.toml",
            "lists/in.toml"
        ]),
        "{doc}"
    );
    assert_eq!(
        files["replaced"][0]["value"],
        json!(["base/t.toml"]),
        "{doc}"
    );
    assert_eq!(
        setting(&doc, "terms.blocklists")["value"],
        json!(["<external>/block.toml"]),
        "{doc}"
    );
    let text = doc.to_string();
    for leak in ["OUTSIDE-DIR", "CLIMB-DIR", root.as_str()] {
        assert!(!text.contains(leak), "{leak} in {doc}");
    }
}

#[test]
fn a_path_setting_shows_relative_to_the_config_root_or_as_external_as_text() {
    let (dir, root) = path_project();
    let text = explain(dir.path(), &["a.md"]);
    assert!(
        text.contains(
            "terms.files = [\"<external>/abs.toml\",\"<external>/up.toml\",\"sub/t.toml\",\"lists/in.toml\"]"
        ),
        "{text}"
    );
    assert!(text.contains("replaced [\"base/t.toml\"]"), "{text}");
    assert!(
        text.contains("terms.blocklists = [\"<external>/block.toml\"]"),
        "{text}"
    );
    for leak in ["OUTSIDE-DIR", "CLIMB-DIR", root.as_str()] {
        assert!(!text.contains(leak), "{leak} in {text}");
    }
}

/// A value that holds URLs among other words, and one that is a URL in full.
const URL_CONFIG: &str = "schema_version = 3\n[terms]\nallow = [\"see https://user:SECRET@host.example:8443/SECRET?SECRET#SECRET now\", \"ftp://host.example/SECRET x\", \"https://user:SECRET@host/x?SECRET#SECRET\"]\n";

#[test]
fn a_url_inside_a_value_keeps_only_its_scheme_host_and_port_with_json() {
    let dir = project_with(URL_CONFIG);
    let doc: Value = serde_json::from_str(&explain(dir.path(), &["--format", "json", "a.md"]))
        .expect("stdout is one JSON document");
    assert!(!doc.to_string().contains("SECRET"), "{doc}");
    assert_eq!(
        setting(&doc, "terms.allow")["value"],
        json!([
            "see https://host.example:8443/... now",
            "ftp://host.example/... x",
            "https://host/x"
        ]),
        "{doc}"
    );
}

#[test]
fn a_url_inside_a_value_keeps_only_its_scheme_host_and_port_as_text() {
    let dir = project_with(URL_CONFIG);
    let text = explain(dir.path(), &["a.md"]);
    assert!(!text.contains("SECRET"), "{text}");
    assert!(
        text.contains(
            "terms.allow = [\"see https://host.example:8443/... now\",\"ftp://host.example/... x\",\"https://host/x\"]"
        ),
        "{text}"
    );
}

/// A refused lint run, and the same refusal of `--explain-config --format json`, carry an
/// error message that quotes the value, in the text notice line and the JSON notice. The notice
/// drops the path and keeps only the scheme, host and port of a URL, and only the scheme of a
/// URL with no authority.
#[rstest]
#[case::url(
    "see https://user:SECRET@host.example:81/SECRET?SECRET#SECRET",
    "`see https://host.example:81/...` is not an accepted value"
)]
#[case::absolute_path("/etc/SECRET/loc", "`<external>/loc` is not an accepted value")]
#[case::url_without_authority("file:/etc/SECRET/list.toml", "`file:/...` is not an accepted value")]
fn the_notice_of_a_refused_run_quotes_no_absolute_path_and_no_url_path(
    #[case] value: &str,
    #[case] expected: &str,
    #[values(&["lint", "a.md"], &["lint", "--format", "json", "a.md"], &["lint", "--explain-config", "--format", "json", "a.md"])]
    args: &[&str],
) {
    let dir = project_with(&format!("schema_version = 3\nlocale = {value:?}\n"));
    let out = slopvac(dir.path())
        .args(args)
        .output()
        .expect("the binary runs");
    assert_eq!(out.status.code(), Some(2));
    let message = if args.contains(&"json") {
        let doc: Value = serde_json::from_slice(&out.stdout).expect("stdout is the lint report");
        doc["notices"][0]["message"]
            .as_str()
            .expect("a notice message")
            .to_owned()
    } else {
        let stdout = String::from_utf8_lossy(&out.stdout);
        stdout
            .lines()
            .find_map(|line| line.strip_prefix("notice[config-invalid-value]: "))
            .unwrap_or_else(|| panic!("no notice line in {stdout}"))
            .to_owned()
    };
    assert!(!message.contains("SECRET"), "{message}");
    assert!(message.starts_with(expected), "{message}");
}

/// A URL named as a terms file or blocklist fails to load. The refusal notice keeps only the
/// URL's scheme, host and port, spelled with its `://`.
#[rstest]
fn the_notice_of_a_terms_file_url_that_fails_to_load_quotes_no_credential(
    #[values("files", "blocklists")] key: &str,
) {
    let dir = project_with(&format!(
        "schema_version = 3\n[terms]\n{key} = [\"https://user:SECRET@host.example/list.toml?SECRET#SECRET\"]\n"
    ));
    let out = slopvac(dir.path())
        .args(["lint", "--format", "json", "a.md"])
        .output()
        .expect("the binary runs");
    assert_eq!(out.status.code(), Some(2));
    let doc: Value = serde_json::from_slice(&out.stdout).expect("stdout is the lint report");
    let notice = &doc["notices"][0];
    assert_eq!(notice["code"], json!("terms-invalid"), "{doc}");
    let message = notice["message"].as_str().expect("a notice message");
    assert!(!message.contains("SECRET"), "{message}");
    assert!(
        message.starts_with("https://host.example/...: "),
        "{message}"
    );
}

/// A missing terms file or blocklist reached through a link under the config root to a
/// directory outside it shows as external in the refusal notice.
#[cfg(unix)]
#[rstest]
fn the_notice_of_a_missing_file_through_a_link_to_an_outside_directory_shows_it_as_external(
    #[values("files", "blocklists")] key: &str,
) {
    let outside = tempfile::tempdir().expect("tempdir");
    fs::create_dir(outside.path().join("private-dir")).expect("outside dir");
    let dir = project_with(&format!(
        "schema_version = 3\n[terms]\n{key} = [\"link/private-dir/list.toml\"]\n"
    ));
    std::os::unix::fs::symlink(outside.path(), dir.path().join("link")).expect("symlink");
    let out = slopvac(dir.path())
        .args(["lint", "--format", "json", "a.md"])
        .output()
        .expect("the binary runs");
    assert_eq!(out.status.code(), Some(2));
    let doc: Value = serde_json::from_slice(&out.stdout).expect("stdout is the lint report");
    let notice = &doc["notices"][0];
    assert_eq!(notice["code"], json!("terms-invalid"), "{doc}");
    let message = notice["message"].as_str().expect("a notice message");
    assert!(!message.contains("private-dir"), "{message}");
    assert!(message.starts_with("<external>/list.toml: "), "{message}");
}

/// A link named with `:` and `?` is a legal Unix file name. The path resolves as the loader
/// opens it, so a link out of the root shows as external in both forms.
#[cfg(unix)]
#[test]
fn a_path_setting_through_a_link_named_like_a_url_shows_as_external() {
    let outside = tempfile::tempdir().expect("tempdir");
    let dir = project_with(
        "schema_version = 3\n[terms]\nfiles = [\"lists:archive?old/list.toml\"]\n",
    );
    std::os::unix::fs::symlink(outside.path(), dir.path().join("lists:archive?old"))
        .expect("symlink");
    let doc: Value = serde_json::from_str(&explain(dir.path(), &["--format", "json", "a.md"]))
        .expect("stdout is one JSON document");
    assert_eq!(
        setting(&doc, "terms.files")["value"],
        json!(["<external>/list.toml"]),
        "{doc}"
    );
    let text = explain(dir.path(), &["a.md"]);
    assert!(
        text.contains("terms.files = [\"<external>/list.toml\"]"),
        "{text}"
    );
}

/// A link under the config root to a directory outside it shows as external in both forms.
#[cfg(unix)]
#[test]
fn a_path_setting_through_a_link_to_an_outside_directory_shows_as_external() {
    let outside = tempfile::tempdir().expect("tempdir");
    fs::create_dir(outside.path().join("private-dir")).expect("outside dir");
    let dir =
        project_with("schema_version = 3\n[terms]\nfiles = [\"link/private-dir/list.toml\"]\n");
    std::os::unix::fs::symlink(outside.path(), dir.path().join("link")).expect("symlink");
    let doc: Value = serde_json::from_str(&explain(dir.path(), &["--format", "json", "a.md"]))
        .expect("stdout is one JSON document");
    assert_eq!(
        setting(&doc, "terms.files")["value"],
        json!(["<external>/list.toml"]),
        "{doc}"
    );
    let text = explain(dir.path(), &["a.md"]);
    assert!(
        text.contains("terms.files = [\"<external>/list.toml\"]"),
        "{text}"
    );
}

/// A whole-value URL whose query or path holds another URL keeps its own path, and the inner
/// URL loses its user-info.
#[test]
fn a_whole_value_url_that_holds_another_url_keeps_its_path() {
    let dir = project_with(
        "schema_version = 3\n[terms]\nallow = [\"https://host/redirect?next=https://other/SECRET\", \"https://host/web/https://u:SECRET@other/x\"]\n",
    );
    let doc: Value = serde_json::from_str(&explain(dir.path(), &["--format", "json", "a.md"]))
        .expect("stdout is one JSON document");
    assert_eq!(
        setting(&doc, "terms.allow")["value"],
        json!(["https://host/redirect", "https://host/web/https://other/x"]),
        "{doc}"
    );
}

/// A whole value is classified by its leading scheme, also one without an authority such as
/// `mailto:`, so neither a URL nested in its query nor whitespace in its query turns it into
/// embedded text.
#[rstest]
#[case::nested_url("mailto:user@example.test?subject=SECRET&body=https://example.test/path")]
#[case::multi_word_subject("mailto:user@example.test?subject=two words SECRET")]
fn a_whole_value_url_loses_the_whole_query(#[case] value: &str) {
    let dir = project_with(&format!(
        "schema_version = 3\n[terms]\nallow = [{value:?}]\n"
    ));
    let doc: Value = serde_json::from_str(&explain(dir.path(), &["--format", "json", "a.md"]))
        .expect("stdout is one JSON document");
    assert!(!doc.to_string().contains("SECRET"), "{doc}");
    assert_eq!(
        setting(&doc, "terms.allow")["value"],
        json!(["mailto:user@example.test"]),
        "{doc}"
    );
    let text = explain(dir.path(), &["a.md"]);
    assert!(!text.contains("SECRET"), "{text}");
    assert!(
        text.contains("terms.allow = [\"mailto:user@example.test\"]"),
        "{text}"
    );
}
