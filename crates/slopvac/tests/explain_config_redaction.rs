//! The redactions `slopvac lint --explain-config` applies to values, in both forms, and the
//! redaction of the notice of a refused `lint --format json` run (`docs/contract/config.md`
//! section 1.4.1).
use std::fs;
use std::path::Path;

use rstest::rstest;
use serde_json::{Value, json};
use snapbox::cmd::{Command, cargo_bin};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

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
fn project_with(config: &str) -> TestResult<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    fs::write(dir.path().join("slopvac.toml"), config)?;
    fs::write(dir.path().join("a.md"), "# Title\n\nText.\n")?;
    Ok(dir)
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
fn setting<'a>(doc: &'a Value, key: &str) -> TestResult<&'a Value> {
    doc["inputs"][0]["settings"]
        .as_array()
        .ok_or("a `settings` list")?
        .iter()
        .find(|s| s["key"] == json!(key))
        .ok_or_else(|| format!("no `{key}` setting in {doc}").into())
}

/// A project whose path-valued settings name files under the config root, outside it with an
/// absolute path, and outside it with `..`. An extended config in `base/` names a file
/// relative to itself, and the project value replaces it.
fn path_project() -> TestResult<(tempfile::TempDir, String)> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let inside = root.join("lists/in.toml");
    let config = format!(
        "schema_version = 3\nextends = [\"base/base.toml\"]\n[terms]\nfiles = [\"/etc/OUTSIDE-DIR/abs.toml\", \"../CLIMB-DIR/up.toml\", \"sub/t.toml\", \"{}\"]\nblocklists = [\"/etc/OUTSIDE-DIR/block.toml\"]\n",
        inside.display(),
    );
    fs::write(root.join("slopvac.toml"), config)?;
    fs::create_dir(root.join("base"))?;
    fs::write(
        root.join("base/base.toml"),
        "schema_version = 3\n[terms]\nfiles = [\"t.toml\"]\n",
    )?;
    fs::write(root.join("a.md"), "# Title\n\nText.\n")?;
    let shown_root = root.display().to_string();
    Ok((dir, shown_root))
}

#[test]
fn a_path_setting_shows_relative_to_the_config_root_or_as_external_with_json() -> TestResult {
    let (dir, root) = path_project()?;
    let doc: Value = serde_json::from_str(&explain(dir.path(), &["--format", "json", "a.md"]))?;
    let files = setting(&doc, "terms.files")?;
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
        setting(&doc, "terms.blocklists")?["value"],
        json!(["<external>/block.toml"]),
        "{doc}"
    );
    let text = doc.to_string();
    for leak in ["OUTSIDE-DIR", "CLIMB-DIR", root.as_str()] {
        assert!(!text.contains(leak), "{leak} in {doc}");
    }
    Ok(())
}

#[test]
fn a_path_setting_shows_relative_to_the_config_root_or_as_external_as_text() -> TestResult {
    let (dir, root) = path_project()?;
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
    Ok(())
}

/// A value that holds URLs among other words, and one that is a URL in full.
const URL_CONFIG: &str = "schema_version = 3\n[terms]\nallow = [\"see https://user:SECRET@host.example:8443/SECRET?SECRET#SECRET now\", \"ftp://host.example/SECRET x\", \"https://user:SECRET@host/x?SECRET#SECRET\"]\n";

#[test]
fn a_url_inside_a_value_keeps_only_its_scheme_host_and_port_with_json() -> TestResult {
    let dir = project_with(URL_CONFIG)?;
    let doc: Value = serde_json::from_str(&explain(dir.path(), &["--format", "json", "a.md"]))?;
    assert!(!doc.to_string().contains("SECRET"), "{doc}");
    assert_eq!(
        setting(&doc, "terms.allow")?["value"],
        json!([
            "see https://host.example:8443/... now",
            "ftp://host.example/... x",
            "https://host/x"
        ]),
        "{doc}"
    );
    Ok(())
}

#[test]
fn a_url_inside_a_value_keeps_only_its_scheme_host_and_port_as_text() -> TestResult {
    let dir = project_with(URL_CONFIG)?;
    let text = explain(dir.path(), &["a.md"]);
    assert!(!text.contains("SECRET"), "{text}");
    assert!(
        text.contains(
            "terms.allow = [\"see https://host.example:8443/... now\",\"ftp://host.example/... x\",\"https://host/x\"]"
        ),
        "{text}"
    );
    Ok(())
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
) -> TestResult {
    let dir = project_with(&format!("schema_version = 3\nlocale = {value:?}\n"))?;
    let out = slopvac(dir.path()).args(args).output()?;
    assert_eq!(out.status.code(), Some(2));
    let message = if args.contains(&"json") {
        let doc: Value = serde_json::from_slice(&out.stdout)?;
        doc["notices"][0]["message"]
            .as_str()
            .ok_or("a notice message")?
            .to_owned()
    } else {
        let stdout = String::from_utf8_lossy(&out.stdout);
        stdout
            .lines()
            .find_map(|line| line.strip_prefix("notice[config-invalid-value]: "))
            .ok_or_else(|| format!("no notice line in {stdout}"))?
            .to_owned()
    };
    assert!(!message.contains("SECRET"), "{message}");
    assert!(message.starts_with(expected), "{message}");
    Ok(())
}

/// A URL named as a terms file or blocklist fails to load. The refusal notice keeps only the
/// URL's scheme, host and port, spelled with its `://`.
#[rstest]
fn the_notice_of_a_terms_file_url_that_fails_to_load_quotes_no_credential(
    #[values("files", "blocklists")] key: &str,
) -> TestResult {
    let dir = project_with(&format!(
        "schema_version = 3\n[terms]\n{key} = [\"https://user:SECRET@host.example/list.toml?SECRET#SECRET\"]\n{VOCABULARY_ON}"
    ))?;
    let out = slopvac(dir.path())
        .args(["lint", "--format", "json", "a.md"])
        .output()?;
    assert_eq!(out.status.code(), Some(2));
    let doc: Value = serde_json::from_slice(&out.stdout)?;
    let notice = &doc["notices"][0];
    assert_eq!(notice["code"], json!("terms-io"), "{doc}");
    let message = notice["message"].as_str().ok_or("a notice message")?;
    assert!(!message.contains("SECRET"), "{message}");
    assert!(
        message.starts_with("https://host.example/...: "),
        "{message}"
    );
    Ok(())
}

/// A rule that reads a blocklist is on, so a blocklist in these configs draws no
/// `config-blocklists-unused` notice ahead of the refusal under test.
const VOCABULARY_ON: &str =
    "[rules]\n\"core:ste-words.word-outside-controlled-vocabulary\" = \"warning\"\n";

/// A missing terms file or blocklist reached through a link under the config root to a
/// directory outside it shows as external in the refusal notice.
#[cfg(unix)]
#[rstest]
fn the_notice_of_a_missing_file_through_a_link_to_an_outside_directory_shows_it_as_external(
    #[values("files", "blocklists")] key: &str,
) -> TestResult {
    let outside = tempfile::tempdir()?;
    fs::create_dir(outside.path().join("private-dir"))?;
    let dir = project_with(&format!(
        "schema_version = 3\n[terms]\n{key} = [\"link/private-dir/list.toml\"]\n{VOCABULARY_ON}"
    ))?;
    std::os::unix::fs::symlink(outside.path(), dir.path().join("link"))?;
    let out = slopvac(dir.path())
        .args(["lint", "--format", "json", "a.md"])
        .output()?;
    assert_eq!(out.status.code(), Some(2));
    let doc: Value = serde_json::from_slice(&out.stdout)?;
    let notice = &doc["notices"][0];
    assert_eq!(notice["code"], json!("terms-io"), "{doc}");
    let message = notice["message"].as_str().ok_or("a notice message")?;
    assert!(!message.contains("private-dir"), "{message}");
    assert!(message.starts_with("<external>/list.toml: "), "{message}");
    Ok(())
}

/// An ordinary path setting that resolves to an in-root file named like a URL shows its full
/// resolved path: the target name is never scanned as a URL.
#[cfg(unix)]
#[test]
fn a_path_setting_resolving_to_an_in_root_file_named_like_a_url_shows_its_full_path() -> TestResult
{
    let dir = project_with("schema_version = 3\n[terms]\nfiles = [\"alias\"]\n")?;
    fs::create_dir(dir.path().join("lists:archive?old"))?;
    fs::write(dir.path().join("lists:archive?old/list.toml"), "")?;
    std::os::unix::fs::symlink("lists:archive?old/list.toml", dir.path().join("alias"))?;
    let doc: Value = serde_json::from_str(&explain(dir.path(), &["--format", "json", "a.md"]))?;
    assert_eq!(
        setting(&doc, "terms.files")?["value"],
        json!(["lists:archive?old/list.toml"]),
        "{doc}"
    );
    let text = explain(dir.path(), &["a.md"]);
    assert!(
        text.contains("terms.files = [\"lists:archive?old/list.toml\"]"),
        "{text}"
    );
    Ok(())
}

/// A link under the config root to a directory outside it shows as external in both forms.
#[cfg(unix)]
#[test]
fn a_path_setting_through_a_link_to_an_outside_directory_shows_as_external() -> TestResult {
    let outside = tempfile::tempdir()?;
    fs::create_dir(outside.path().join("private-dir"))?;
    let dir =
        project_with("schema_version = 3\n[terms]\nfiles = [\"link/private-dir/list.toml\"]\n")?;
    std::os::unix::fs::symlink(outside.path(), dir.path().join("link"))?;
    let doc: Value = serde_json::from_str(&explain(dir.path(), &["--format", "json", "a.md"]))?;
    assert_eq!(
        setting(&doc, "terms.files")?["value"],
        json!(["<external>/list.toml"]),
        "{doc}"
    );
    let text = explain(dir.path(), &["a.md"]);
    assert!(
        text.contains("terms.files = [\"<external>/list.toml\"]"),
        "{text}"
    );
    Ok(())
}

/// A link whose own name holds `:?` and points outside the project shows as external: the value
/// is resolved as a path before any URL cut, so the cut at `?` cannot make it look in-project.
/// The label is spelled from the redacted URL `lists:`, not from the file the link names.
#[cfg(unix)]
#[test]
fn a_path_setting_naming_a_link_with_a_colon_query_in_its_name_shows_as_external() -> TestResult {
    let outside = tempfile::tempdir()?;
    fs::write(outside.path().join("list.toml"), "")?;
    let dir = project_with("schema_version = 3\n[terms]\nfiles = [\"lists:?old\"]\n")?;
    std::os::unix::fs::symlink(
        outside.path().join("list.toml"),
        dir.path().join("lists:?old"),
    )?;
    let doc: Value = serde_json::from_str(&explain(dir.path(), &["--format", "json", "a.md"]))?;
    assert_eq!(
        setting(&doc, "terms.files")?["value"],
        json!(["<external>/lists:"]),
        "{doc}"
    );
    Ok(())
}

/// An existing entry named like a URL is a path: it is found by its own spelling, and the label
/// then loses the query a URL would lose (config.md, section 1.4.1).
#[cfg(unix)]
#[test]
fn an_existing_url_shaped_path_setting_shows_no_query() -> TestResult {
    let name = "mailto:reader@example.test?subject=REDACT_ME";
    let dir = project_with(&format!(
        "schema_version = 3\n[terms]\nfiles = [\"{name}\"]\n"
    ))?;
    fs::write(dir.path().join(name), "")?;
    let json_out = explain(dir.path(), &["--format", "json", "a.md"]);
    let doc: Value = serde_json::from_str(&json_out)?;
    assert_eq!(
        setting(&doc, "terms.files")?["value"],
        json!(["mailto:reader@example.test"]),
        "{doc}"
    );
    let text = explain(dir.path(), &["a.md"]);
    assert!(
        text.contains("terms.files = [\"mailto:reader@example.test\"]"),
        "{text}"
    );
    assert!(!json_out.contains("REDACT_ME") && !text.contains("REDACT_ME"));
    Ok(())
}

/// A URL-shaped entry names an existing file whose physical path collapses `://` to `:/`. The
/// label comes from the URL redacted before any path work, so the password never shows, in
/// either form, for the value or for the value it replaces (config.md, section 1.4.1).
#[cfg(unix)]
#[test]
fn an_existing_url_path_setting_with_user_info_never_shows_the_password() -> TestResult {
    let url = "https://user:REDACT_ME@example.test/list.toml";
    let dir = project_with(&format!(
        "schema_version = 3\nextends = [\"base/base.toml\"]\n[terms]\nfiles = [\"{url}\"]\n"
    ))?;
    fs::create_dir(dir.path().join("base"))?;
    fs::write(
        dir.path().join("base/base.toml"),
        format!("schema_version = 3\n[terms]\nfiles = [\"{url}\"]\n"),
    )?;
    for parent in ["", "base/"] {
        let host = dir
            .path()
            .join(format!("{parent}https:/user:REDACT_ME@example.test"));
        fs::create_dir_all(&host)?;
        fs::write(host.join("list.toml"), "")?;
    }
    let json_out = explain(dir.path(), &["--format", "json", "a.md"]);
    let doc: Value = serde_json::from_str(&json_out)?;
    let files = setting(&doc, "terms.files")?;
    assert_eq!(
        files["value"],
        json!(["https:/example.test/list.toml"]),
        "{doc}"
    );
    assert_eq!(
        files["replaced"][0]["value"],
        json!(["base/https:/example.test/list.toml"]),
        "{doc}"
    );
    let text = explain(dir.path(), &["a.md"]);
    assert!(
        text.contains("terms.files = [\"https:/example.test/list.toml\"]"),
        "{text}"
    );
    assert!(
        text.contains("replaced [\"base/https:/example.test/list.toml\"]"),
        "{text}"
    );
    assert!(!json_out.contains("REDACT_ME"), "{json_out}");
    assert!(!text.contains("REDACT_ME"), "{text}");
    Ok(())
}

/// An ordinary file name with a space, `?` or `#` is no URL, so its label is not cut.
#[cfg(unix)]
#[rstest]
#[case::space_and_query("my notes?draft.toml")]
#[case::space_and_fragment("my notes#v2.toml")]
#[case::query("notes?draft.toml")]
#[case::fragment("notes#v2.toml")]
fn an_existing_ordinary_file_name_shows_whole(#[case] name: &str) -> TestResult {
    let dir = project_with(&format!(
        "schema_version = 3\n[terms]\nfiles = [\"{name}\"]\n"
    ))?;
    fs::write(dir.path().join(name), "")?;
    let doc: Value = serde_json::from_str(&explain(dir.path(), &["--format", "json", "a.md"]))?;
    assert_eq!(
        setting(&doc, "terms.files")?["value"],
        json!([name]),
        "{doc}"
    );
    let text = explain(dir.path(), &["a.md"]);
    assert!(
        text.contains(&format!("terms.files = [\"{name}\"]")),
        "{text}"
    );
    Ok(())
}

/// A URL entry whose scheme directory links outside the project shows as external by its host:
/// the authority is its last component, and it loses its user-info in both forms.
/// With a `?` before the `@`, the user-info may hold the `?`, so the host is not shown either.
#[cfg(unix)]
#[rstest]
#[case::user_info("https://user:REDACT_ME@example.test", "<external>/example.test")]
#[case::ambiguous_user_info("https://user:REDACT_ME?x@example.test", "<external>/https:")]
fn an_external_url_path_setting_with_user_info_shows_only_the_host(
    #[case] url: &str,
    #[case] shown: &str,
) -> TestResult {
    let outside = tempfile::tempdir()?;
    let dir = project_with(&format!(
        "schema_version = 3\n[terms]\nfiles = [\"{url}\"]\n"
    ))?;
    std::os::unix::fs::symlink(outside.path(), dir.path().join("https:"))?;
    let json_out = explain(dir.path(), &["--format", "json", "a.md"]);
    let doc: Value = serde_json::from_str(&json_out)?;
    assert_eq!(
        setting(&doc, "terms.files")?["value"],
        json!([shown]),
        "{doc}"
    );
    let text = explain(dir.path(), &["a.md"]);
    assert!(
        text.contains(&format!("terms.files = [\"{shown}\"]")),
        "{text}"
    );
    assert!(!json_out.contains("REDACT_ME"), "{json_out}");
    assert!(!text.contains("REDACT_ME"), "{text}");
    Ok(())
}

/// An unresolved child under a URL-shaped link to an outside directory shows as external: it is
/// classified from the original text, and its label comes from the text before the query, never
/// from a name inside the query.
#[cfg(unix)]
#[test]
fn an_unresolved_child_under_a_url_shaped_link_to_an_outside_directory_shows_as_external()
-> TestResult {
    let outside = tempfile::tempdir()?;
    let dir =
        project_with("schema_version = 3\n[terms]\nfiles = [\"link:?token=prefix/REDACT_ME\"]\n")?;
    std::os::unix::fs::symlink(outside.path(), dir.path().join("link:?token=prefix"))?;
    let json_out = explain(dir.path(), &["--format", "json", "a.md"]);
    let doc: Value = serde_json::from_str(&json_out)?;
    assert_eq!(
        setting(&doc, "terms.files")?["value"],
        json!(["<external>/link:"]),
        "{doc}"
    );
    assert!(!json_out.contains("REDACT_ME"), "{json_out}");
    Ok(())
}

/// A URL entry whose scheme directory links outside the project, with a token after a `/` in its
/// query, shows as `<external>/` and the last path segment of the redacted URL, in both forms,
/// for each path setting, as the value and as the value it replaces (config.md, section 1.4.1).
#[cfg(unix)]
#[rstest]
fn an_external_url_path_setting_labels_from_the_redacted_url(
    #[values("files", "blocklists")] key: &str,
    #[values(false, true)] overridden: bool,
) -> TestResult {
    let url = "https://example.test/list.toml?token=prefix/REDACT_ME";
    let outside = tempfile::tempdir()?;
    let extends = if overridden {
        "extends = [\"base/base.toml\"]\n"
    } else {
        ""
    };
    let dir = project_with(&format!(
        "schema_version = 3\n{extends}[terms]\n{key} = [\"{url}\"]\n"
    ))?;
    std::os::unix::fs::symlink(outside.path(), dir.path().join("https:"))?;
    if overridden {
        fs::create_dir(dir.path().join("base"))?;
        fs::write(
            dir.path().join("base/base.toml"),
            format!("schema_version = 3\n[terms]\n{key} = [\"{url}\"]\n"),
        )?;
        std::os::unix::fs::symlink(outside.path(), dir.path().join("base/https:"))?;
    }
    let json_out = explain(dir.path(), &["--format", "json", "a.md"]);
    let doc: Value = serde_json::from_str(&json_out)?;
    let entry = setting(&doc, &format!("terms.{key}"))?;
    assert_eq!(entry["value"], json!(["<external>/list.toml"]), "{doc}");
    let text = explain(dir.path(), &["a.md"]);
    assert!(
        text.contains(&format!("terms.{key} = [\"<external>/list.toml\"]")),
        "{text}"
    );
    if overridden {
        assert_eq!(
            entry["replaced"][0]["value"],
            json!(["<external>/list.toml"]),
            "{doc}"
        );
        assert!(
            text.contains("replaced [\"<external>/list.toml\"]"),
            "{text}"
        );
    }
    assert!(!json_out.contains("REDACT_ME"), "{json_out}");
    assert!(!text.contains("REDACT_ME"), "{text}");
    Ok(())
}

/// A Windows drive prefix is no URL scheme on any OS, so a name after it keeps its `#` and `?`.
#[cfg(unix)]
#[rstest]
#[case::backslash("C:\\drafts\\notes#draft.toml")]
#[case::slash("C:/drafts/notes?draft.toml")]
fn a_windows_drive_path_setting_shows_whole(#[case] name: &str) -> TestResult {
    let dir = project_with(&format!(
        "schema_version = 3\n[terms]\nfiles = [{name:?}]\n"
    ))?;
    let file = dir.path().join(name);
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&file, "")?;
    let doc: Value = serde_json::from_str(&explain(dir.path(), &["--format", "json", "a.md"]))?;
    assert_eq!(
        setting(&doc, "terms.files")?["value"],
        json!([name]),
        "{doc}"
    );
    let text = explain(dir.path(), &["a.md"]);
    // The text form escapes each `\` of the JSON spelling once more for the terminal.
    let shown = json!(name).to_string().replace('\\', "\\\\");
    assert!(text.contains(&format!("terms.files = [{shown}]")), "{text}");
    Ok(())
}

/// A whole-value URL whose query or path holds another URL keeps its own path, and the inner
/// URL loses its user-info.
#[test]
fn a_whole_value_url_that_holds_another_url_keeps_its_path() -> TestResult {
    let dir = project_with(
        "schema_version = 3\n[terms]\nallow = [\"https://host/redirect?next=https://other/SECRET\", \"https://host/web/https://u:SECRET@other/x\"]\n",
    )?;
    let doc: Value = serde_json::from_str(&explain(dir.path(), &["--format", "json", "a.md"]))?;
    assert_eq!(
        setting(&doc, "terms.allow")?["value"],
        json!(["https://host/redirect", "https://host/web/https://other/x"]),
        "{doc}"
    );
    Ok(())
}

/// A whole value is classified by its leading scheme, also one without an authority such as
/// `mailto:`, so neither a URL nested in its query nor whitespace in its query turns it into
/// embedded text.
#[rstest]
#[case::nested_url("mailto:user@example.test?subject=SECRET&body=https://example.test/path")]
#[case::multi_word_subject("mailto:user@example.test?subject=two words SECRET")]
fn a_whole_value_url_loses_the_whole_query(#[case] value: &str) -> TestResult {
    let dir = project_with(&format!(
        "schema_version = 3\n[terms]\nallow = [{value:?}]\n"
    ))?;
    let doc: Value = serde_json::from_str(&explain(dir.path(), &["--format", "json", "a.md"]))?;
    assert!(!doc.to_string().contains("SECRET"), "{doc}");
    assert_eq!(
        setting(&doc, "terms.allow")?["value"],
        json!(["mailto:user@example.test"]),
        "{doc}"
    );
    let text = explain(dir.path(), &["a.md"]);
    assert!(!text.contains("SECRET"), "{text}");
    assert!(
        text.contains("terms.allow = [\"mailto:user@example.test\"]"),
        "{text}"
    );
    Ok(())
}

/// An authorityless URL in a path setting loses its query in both forms, also with a malformed
/// escape in the query.
#[rstest]
#[case::subject("mailto:reader@example.test?subject=REDACT_ME")]
#[case::fragment("mailto:reader@example.test#REDACT_ME")]
#[case::bad_escape("mailto:reader@example.test?subject=50% REDACT_ME")]
fn an_authorityless_url_in_a_path_setting_loses_its_query(#[case] value: &str) -> TestResult {
    let dir = project_with(&format!(
        "schema_version = 3\n[terms]\nfiles = [{value:?}]\n"
    ))?;
    let doc: Value = serde_json::from_str(&explain(dir.path(), &["--format", "json", "a.md"]))?;
    assert!(!doc.to_string().contains("REDACT_ME"), "{doc}");
    assert_eq!(
        setting(&doc, "terms.files")?["value"],
        json!(["mailto:reader@example.test"]),
        "{doc}"
    );
    let text = explain(dir.path(), &["a.md"]);
    assert!(!text.contains("REDACT_ME"), "{text}");
    assert!(
        text.contains("terms.files = [\"mailto:reader@example.test\"]"),
        "{text}"
    );
    Ok(())
}

/// `lists://archive%/list.toml` is a legal Unix path the loader follows: a link `archive%` out
/// of the root shows as external in both forms, though the text is not a valid URL.
#[cfg(unix)]
#[test]
fn a_path_setting_through_a_link_with_a_bare_percent_shows_as_external() -> TestResult {
    let outside = tempfile::tempdir()?;
    let dir =
        project_with("schema_version = 3\n[terms]\nfiles = [\"lists://archive%/list.toml\"]\n")?;
    fs::create_dir(dir.path().join("lists:"))?;
    std::os::unix::fs::symlink(outside.path(), dir.path().join("lists:/archive%"))?;
    let doc: Value = serde_json::from_str(&explain(dir.path(), &["--format", "json", "a.md"]))?;
    assert_eq!(
        setting(&doc, "terms.files")?["value"],
        json!(["<external>/list.toml"]),
        "{doc}"
    );
    let text = explain(dir.path(), &["a.md"]);
    assert!(
        text.contains("terms.files = [\"<external>/list.toml\"]"),
        "{text}"
    );
    Ok(())
}

/// An external config's `mailto:` path setting shows as external with no query, in both forms.
#[test]
fn an_external_authorityless_url_path_setting_shows_no_query() -> TestResult {
    let outer = tempfile::tempdir()?;
    let proj = outer.path().join("proj");
    let shared = outer.path().join("shared");
    fs::create_dir(&proj)?;
    fs::create_dir(&shared)?;
    fs::write(
        proj.join("slopvac.toml"),
        "schema_version = 3\nextends = [\"../shared/base.toml\"]\n",
    )?;
    fs::write(proj.join("a.md"), "# Title\n\nText.\n")?;
    fs::write(
        shared.join("base.toml"),
        "schema_version = 3\n[terms]\nfiles = [\"mailto:reader@example.test?subject=PRIVATE\"]\n",
    )?;
    let json_out = explain(&proj, &["--format", "json", "a.md"]);
    let text = explain(&proj, &["a.md"]);
    for out in [&json_out, &text] {
        assert!(!out.contains("PRIVATE"), "{out}");
        assert!(!out.contains("subject="), "{out}");
    }
    assert!(
        text.contains("terms.files = [\"<external>/mailto:reader@example.test\"]"),
        "{text}"
    );
    let doc: Value = serde_json::from_str(&json_out)?;
    assert_eq!(
        setting(&doc, "terms.files")?["value"],
        json!(["<external>/mailto:reader@example.test"]),
        "{doc}"
    );
    Ok(())
}

/// A real in-root path `lists://archive%/list.toml` shows as that path, not as `lists:`.
#[cfg(unix)]
#[test]
fn an_in_root_path_with_a_bare_percent_shows_in_full() -> TestResult {
    let dir =
        project_with("schema_version = 3\n[terms]\nfiles = [\"lists://archive%/list.toml\"]\n")?;
    fs::create_dir_all(dir.path().join("lists:/archive%"))?;
    fs::write(dir.path().join("lists:/archive%/list.toml"), "")?;
    let doc: Value = serde_json::from_str(&explain(dir.path(), &["--format", "json", "a.md"]))?;
    assert_eq!(
        setting(&doc, "terms.files")?["value"],
        json!(["lists:/archive%/list.toml"]),
        "{doc}"
    );
    Ok(())
}

/// A URL value with a bare percent in its query keeps its scheme, host and path.
#[test]
fn a_url_with_a_bare_percent_in_its_query_keeps_its_path() -> TestResult {
    let dir = project_with(
        "schema_version = 3\n[terms]\nallow = [\"https://example.test/list?discount=50%\"]\n",
    )?;
    let doc: Value = serde_json::from_str(&explain(dir.path(), &["--format", "json", "a.md"]))?;
    assert_eq!(
        setting(&doc, "terms.allow")?["value"],
        json!(["https://example.test/list"]),
        "{doc}"
    );
    Ok(())
}
