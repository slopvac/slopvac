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

/// The file-system setup a labelled value needs, made under `outer`, which holds the project in
/// `proj/` and a directory outside it in `outside/`.
#[derive(Debug, Clone, Copy)]
enum Setup {
    /// Nothing exists at the value.
    None,
    /// The value names a file that exists, at the path the operating system reads.
    File(&'static str),
    /// `proj/<name>` is a link to `outside/`.
    LinkOut(&'static str),
    /// `outer/back` is a link to `proj/inside/`, so `../back/...` lies inside.
    LinkBackIn,
}

impl Setup {
    fn make(self, outer: &Path) -> TestResult {
        let proj = outer.join("proj");
        match self {
            Self::None => {}
            Self::File(path) => {
                let file = proj.join(path);
                fs::create_dir_all(file.parent().ok_or("a parent")?)?;
                fs::write(file, "")?;
            }
            #[cfg(unix)]
            Self::LinkOut(name) => {
                std::os::unix::fs::symlink(outer.join("outside"), proj.join(name))?;
            }
            #[cfg(unix)]
            Self::LinkBackIn => {
                fs::create_dir(proj.join("inside"))?;
                std::os::unix::fs::symlink(proj.join("inside"), outer.join("back"))?;
            }
            #[cfg(not(unix))]
            Self::LinkOut(_) | Self::LinkBackIn => {}
        }
        Ok(())
    }
}

/// The text that no output may hold for these values.
const SECRET: &str = "REDACT_ME";

/// The labels of path-setting values from the security reviews of slopvac-8l4.23.209, in both
/// forms, as the final value and as a replaced one, for both path settings. The label is exact,
/// the run exits 0, and neither stream holds the secret or a panic.
#[rstest]
#[case::url_over_an_existing_collapsed_path(
    "https://user:REDACT_ME@example.test/list.toml",
    Setup::File("https:/user:REDACT_ME@example.test/list.toml"),
    "https://example.test/list.toml"
)]
#[case::url_query_after_a_slash_under_an_outside_link(
    "https://example.test/list.toml?token=prefix/REDACT_ME",
    Setup::LinkOut("https:"),
    "https://example.test/list.toml"
)]
#[case::url_with_user_info_and_no_path_under_an_outside_link(
    "https://user:REDACT_ME@example.test",
    Setup::LinkOut("https:"),
    "https://example.test/"
)]
#[case::query_before_the_at_sign(
    "https://user:REDACT_ME?x@example.test",
    Setup::LinkOut("https:"),
    "<redacted>"
)]
#[case::colon_name_under_an_outside_link(
    "link:?token=prefix/REDACT_ME",
    Setup::LinkOut("link:?token=prefix"),
    "<redacted>"
)]
#[case::text_before_a_url(
    "aé https://demo:REDACT_ME@example.test/list.toml",
    Setup::None,
    "<redacted>"
)]
#[case::climb_into_the_project_through_a_link(
    "../back/https://demo:REDACT_ME@example.test/list.toml",
    Setup::LinkBackIn,
    "<redacted>"
)]
#[case::mailto_query(
    "mailto:reader@example.test?subject=REDACT_ME",
    Setup::None,
    "<redacted>"
)]
#[case::mailto_fragment("mailto:reader@example.test#REDACT_ME", Setup::None, "<redacted>")]
#[case::bare_percent_host_is_a_url(
    "lists://archive%/list.toml",
    Setup::File("lists:/archive%/list.toml"),
    "lists://archive%/list.toml"
)]
#[case::space_and_query(
    "my notes?draft.toml",
    Setup::File("my notes?draft.toml"),
    "my notes?draft.toml"
)]
#[case::space_and_fragment(
    "my notes#v2.toml",
    Setup::File("my notes#v2.toml"),
    "my notes#v2.toml"
)]
#[case::drive_backslash(
    "C:\\drafts\\notes#draft.toml",
    Setup::None,
    "C:\\drafts\\notes#draft.toml"
)]
#[case::drive_slash_query(
    "C:/drafts/notes?draft.toml",
    Setup::None,
    "C:/drafts/notes?draft.toml"
)]
#[case::drive_double_slash("C://drafts/notes.toml", Setup::None, "C:/drafts/notes.toml")]
#[case::link_into_the_project("alias", Setup::File("lists:archive?old/list.toml"), "alias")]
fn a_path_setting_value_shows_its_label(
    #[case] value: &str,
    #[case] setup: Setup,
    #[case] label: &str,
) -> TestResult {
    if cfg!(not(unix)) && matches!(setup, Setup::LinkOut(_) | Setup::LinkBackIn) {
        return Ok(());
    }
    let outer = tempfile::tempdir()?;
    let proj = outer.path().join("proj");
    fs::create_dir_all(outer.path().join("outside"))?;
    fs::create_dir(&proj)?;
    // Both path settings hold the value. An override for `a.md` replaces it, so the record of
    // `a.md` lists it as replaced and the record of `b.md` shows it as the final value.
    fs::write(
        proj.join("slopvac.toml"),
        format!(
            "schema_version = 3\n\n[terms]\nfiles = [{value:?}]\nblocklists = [{value:?}]\n\n[[overrides]]\nfiles = [\"a.md\"]\n\n[overrides.terms]\nfiles = [\"plain.toml\"]\nblocklists = [\"plain.toml\"]\n"
        ),
    )?;
    for input in ["a.md", "b.md"] {
        fs::write(proj.join(input), "# Title\n\nText.\n")?;
    }
    setup.make(outer.path())?;
    #[cfg(unix)]
    if value == "alias" {
        std::os::unix::fs::symlink("lists:archive?old/list.toml", proj.join("alias"))?;
    }
    // Per input: the final value, and the value it replaced.
    let expected = [
        (json!(["plain.toml"]), Some(json!([label]))),
        (json!([label]), None),
    ];
    let mut outputs = Vec::new();
    for format in ["json", "text"] {
        let out = slopvac(&proj)
            .args([
                "lint",
                "--explain-config",
                "--format",
                format,
                "a.md",
                "b.md",
            ])
            .output()?;
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        let (stdout, stderr) = (
            String::from_utf8(out.stdout)?,
            String::from_utf8(out.stderr)?,
        );
        assert!(!stderr.contains("panicked"), "{stderr}");
        for key in ["terms.files", "terms.blocklists"] {
            for (index, (shown, replaced_by)) in expected.iter().enumerate() {
                if format == "json" {
                    let doc: Value = serde_json::from_str(&stdout)?;
                    let entry = doc["inputs"][index]["settings"]
                        .as_array()
                        .ok_or("a `settings` list")?
                        .iter()
                        .find(|s| s["key"] == json!(key))
                        .ok_or_else(|| format!("no `{key}` setting in {doc}"))?;
                    assert_eq!(&entry["value"], shown, "{doc}");
                    assert_eq!(
                        entry["replaced"].get(0).map(|r| &r["value"]),
                        replaced_by.as_ref(),
                        "{doc}"
                    );
                } else {
                    // The record of the input, its setting's line, then the line of the value
                    // it replaced, if any. The text form escapes each value for the terminal.
                    let record = stdout.split("\n\n").nth(index).ok_or("a record")?;
                    let prefix = format!("{key} = ");
                    let mut lines = record.lines().skip_while(|l| !l.starts_with(&prefix));
                    let value_of = |line: Option<&str>, prefix: &str| {
                        line.and_then(|l| l.trim_start().strip_prefix(prefix))
                            .and_then(|rest| rest.split("  [").next())
                            .map(str::to_owned)
                    };
                    assert_eq!(
                        value_of(lines.next(), &prefix),
                        Some(slopvac_sanitize::line(&shown.to_string())),
                        "{stdout}"
                    );
                    assert_eq!(
                        value_of(lines.next(), "replaced "),
                        replaced_by
                            .as_ref()
                            .map(|v| slopvac_sanitize::line(&v.to_string())),
                        "{stdout}"
                    );
                }
            }
        }
        outputs.push(stdout);
        outputs.push(stderr);
    }
    for out in outputs {
        assert!(!out.contains(SECRET), "{out}");
    }
    Ok(())
}
