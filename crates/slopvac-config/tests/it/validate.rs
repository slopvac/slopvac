//! `slopvac validate` through its command definition.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::common;

use std::fs;
use std::path::PathBuf;

use common::NoPresets;
use slopvac_config::Code;
use slopvac_config::validate::{CONFIG_SCHEMA, FRONTMATTER_SCHEMA, NoContentChecks, command, run};
use tempfile::TempDir;

struct Project {
    dir: TempDir,
}

impl Project {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join(".git")).unwrap();
        Self { dir }
    }

    fn root(&self) -> PathBuf {
        fs::canonicalize(self.dir.path()).unwrap()
    }

    fn write(&self, rel: &str, text: &str) {
        let p = self.root().join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn validate(&self, args: &[&str]) -> (u8, String) {
        let mut line = vec!["validate"];
        line.extend_from_slice(args);
        let matches = command().try_get_matches_from(line).unwrap();
        let mut out = Vec::new();
        let code = run(
            &matches,
            &self.root(),
            &NoPresets,
            &NoContentChecks,
            &mut out,
        )
        .unwrap();
        (code, String::from_utf8(out).unwrap())
    }
}

#[test]
fn a_clean_project_exits_zero() {
    let p = Project::new();
    p.write("slopvac.toml", "schema_version = 3\n");
    p.write(
        "docs/a.md",
        "---\nslopvac:\n  v: 3\n  locale: en-GB\n---\nBody\n",
    );
    let (code, out) = p.validate(&["docs"]);
    assert_eq!(
        (code, out.as_str()),
        (0, "checked 2 file(s): 0 problem(s)\n")
    );
}

#[test]
fn a_front_matter_error_is_rendered_with_its_position_and_exits_one() {
    let p = Project::new();
    p.write("slopvac.toml", "schema_version = 3\n");
    p.write(
        "docs/a.md",
        "---\nslopvac:\n  v: 3\n  profil: strict\n---\nBody\n",
    );
    let (code, out) = p.validate(&["docs"]);
    assert_eq!(code, 1);
    assert!(
        out.contains("error[config-unknown-key]: unknown key `profil`"),
        "{out}"
    );
    assert!(out.contains("--> docs/a.md:4:3"), "{out}");
    assert!(out.contains("did you mean `profile`?"), "{out}");
    assert!(out.ends_with("checked 2 file(s): 1 problem(s)\n"), "{out}");
}

#[test]
fn each_error_class_in_a_document_gets_its_own_code() {
    let cases: [(&str, &str, Code); 5] = [
        ("a.md", "---\nslopvac: [\n---\n", Code::Parse),
        (
            "a.md",
            "---\nslopvac:\n  locale: en-GB\n---\n",
            Code::MissingKey,
        ),
        (
            "a.md",
            "---\nslopvac:\n  v: 3\n  locale: fr\n---\n",
            Code::InvalidValue,
        ),
        (
            "a.md",
            "---\nslopvac:\n  v: 3\n  rules:\n    core:x: off\n---\n",
            Code::FrontmatterFieldDenied,
        ),
        (
            "a.md",
            "<!-- slopvac: contexts=code -->\n",
            Code::UnknownKey,
        ),
    ];
    for (file, text, code) in cases {
        let p = Project::new();
        p.write("slopvac.toml", "schema_version = 3\n");
        p.write(file, text);
        let (exit, out) = p.validate(&[file]);
        assert_eq!(exit, 1, "{text:?}");
        assert!(
            out.contains(&format!("[{}]", code.as_str())),
            "{text:?}: {out}"
        );
    }
}

#[test]
fn a_2x_config_exits_two_and_points_at_migrate() {
    let p = Project::new();
    p.write("slopvac.toml", "profile = \"normal\"\n");
    p.write("a.md", "text\n");
    let (code, out) = p.validate(&["a.md"]);
    assert_eq!(code, 2);
    assert!(out.contains("config-legacy-version"), "{out}");
    assert!(out.contains("slopvac migrate"), "{out}");
}

#[test]
fn an_invalid_config_exits_two_with_the_key_position() {
    let p = Project::new();
    p.write(
        "slopvac.toml",
        "schema_version = 3\n\n[thresholds]\nmax_eror = 0\n",
    );
    let (code, out) = p.validate(&[]);
    assert_eq!(code, 2);
    assert!(out.contains("--> slopvac.toml:4:1"), "{out}");
}

#[test]
fn a_terms_file_that_does_not_exist_is_reported_at_the_setting() {
    let p = Project::new();
    p.write(
        "slopvac.toml",
        "schema_version = 3\n\n[terms]\nfiles = [\"terms.toml\", \"present.toml\"]\n",
    );
    p.write("present.toml", "");
    let (code, out) = p.validate(&[]);
    assert_eq!(code, 1);
    assert!(
        out.contains("`terms.files` names `terms.toml`, which is not a file"),
        "{out}"
    );
    assert!(out.contains("--> slopvac.toml:4:1"), "{out}");
    assert!(!out.contains("present.toml"), "{out}");
}

#[test]
fn excluded_documents_are_skipped() {
    let p = Project::new();
    p.write(
        "slopvac.toml",
        "schema_version = 3\nexclude = [\"vendor/**\"]\n",
    );
    p.write("vendor/a.md", "---\nslopvac:\n  nonsense: 1\n---\n");
    p.write("docs/b.md", "text\n");
    let (code, out) = p.validate(&["."]);
    assert_eq!(
        (code, out.as_str()),
        (0, "checked 2 file(s): 0 problem(s)\n")
    );
}

/// A block that opens an HTML file is page content, not front matter: lint skips it, so
/// `validate` does too.
#[rstest::rstest]
#[case::named("docs/a.html")]
#[case::bare("docs/.html")]
#[case::upper("docs/A.HTML")]
fn an_html_file_that_opens_with_a_bad_front_matter_block_reports_no_error(#[case] rel: &str) {
    let p = Project::new();
    p.write("slopvac.toml", "schema_version = 3\n");
    p.write(
        rel,
        "---\nslopvac:\n  v: 3\n  profil: strict\n---\n<p>x</p>\n",
    );
    let (code, out) = p.validate(&["docs"]);
    assert_eq!(
        (code, out.as_str()),
        (0, "checked 2 file(s): 0 problem(s)\n")
    );
}

/// Lint classifies a name lossily (`to_string_lossy`), so a non-UTF-8 stem with a valid suffix
/// is still a document; `validate` selects it and, for `.html`, skips its front matter.
#[cfg(target_os = "linux")]
fn write_raw_name(p: &Project, name: &[u8], text: &str) {
    use std::os::unix::ffi::OsStrExt;
    let dir = p.root().join("docs");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(std::ffi::OsStr::from_bytes(name)), text).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn a_non_utf8_md_name_is_selected() {
    let p = Project::new();
    p.write("slopvac.toml", "schema_version = 3\n");
    write_raw_name(
        &p,
        b"bad\xFF.md",
        "---\nslopvac:\n  v: 3\n  profil: strict\n---\nBody\n",
    );
    let (code, out) = p.validate(&["docs"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("unknown key `profil`"), "{out}");
    assert!(out.ends_with("checked 2 file(s): 1 problem(s)\n"), "{out}");
}

#[cfg(target_os = "linux")]
#[test]
fn a_non_utf8_html_name_skips_front_matter() {
    let p = Project::new();
    p.write("slopvac.toml", "schema_version = 3\n");
    write_raw_name(
        &p,
        b"bad\xFF.html",
        "---\nslopvac:\n  v: 3\n  profil: strict\n---\n<p>x</p>\n",
    );
    let (code, out) = p.validate(&["docs"]);
    assert_eq!(
        (code, out.as_str()),
        (0, "checked 2 file(s): 0 problem(s)\n")
    );
}

#[test]
fn an_html_file_still_reports_a_bad_inline_directive() {
    let p = Project::new();
    p.write("slopvac.toml", "schema_version = 3\n");
    p.write("docs/a.html", "<!-- slopvac: contexts=code -->\n<p>x</p>\n");
    let (code, out) = p.validate(&["docs"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains(Code::UnknownKey.as_str()), "{out}");
}

/// Discovery registers `.html` only, so the walk skips `.htm`, as lint does.
#[test]
fn a_htm_file_is_not_walked() {
    let p = Project::new();
    p.write("slopvac.toml", "schema_version = 3\n");
    p.write("docs/a.htm", "<!-- slopvac: contexts=code -->\n");
    let (code, out) = p.validate(&["docs"]);
    assert_eq!(
        (code, out.as_str()),
        (0, "checked 1 file(s): 0 problem(s)\n")
    );
}

#[test]
fn walking_a_directory_reads_documents_only() {
    let p = Project::new();
    p.write("slopvac.toml", "schema_version = 3\n");
    p.write("docs/a.md", "text\n");
    p.write("docs/b.rst", "text\n");
    p.write("docs/image.png", "not text");
    p.write("docs/code.rs", "// slopvac: nonsense=1\n");
    let (code, out) = p.validate(&["docs"]);
    assert_eq!(
        (code, out.as_str()),
        (0, "checked 3 file(s): 0 problem(s)\n")
    );
}

/// Lint walks hidden files and directories and matches by name suffix, so a bare `.md` and a
/// file under `.github` are documents. Validate must check the same files.
#[test]
fn walking_a_directory_finds_the_hidden_documents_lint_finds() {
    let p = Project::new();
    p.write("slopvac.toml", "schema_version = 3\n");
    p.write("docs/.md", "text\n");
    p.write("docs/.hidden/a.md", "text\n");
    p.write("docs/.notes.TXT", "text\n");
    // The count holds the config file and the three documents.
    let (code, out) = p.validate(&["docs"]);
    assert_eq!(
        (code, out.as_str()),
        (0, "checked 4 file(s): 0 problem(s)\n")
    );
}

#[test]
fn an_explicit_config_applies_to_every_file() {
    let p = Project::new();
    p.write(
        "custom/team.toml",
        "schema_version = 3\n[frontmatter]\nallow = [\"rules\"]\n",
    );
    p.write(
        "a.md",
        "---\nslopvac:\n  v: 3\n  rules:\n    core:x: \"off\"\n---\n",
    );
    let (code, _) = p.validate(&["a.md"]);
    assert_eq!(code, 1);
    let (code, out) = p.validate(&["--config", "custom/team.toml", "a.md"]);
    assert_eq!(
        (code, out.as_str()),
        (0, "checked 2 file(s): 0 problem(s)\n")
    );
}

#[test]
fn quiet_prints_problems_only() {
    let p = Project::new();
    p.write("slopvac.toml", "schema_version = 3\n");
    let (code, out) = p.validate(&["--quiet"]);
    assert_eq!((code, out.as_str()), (0, ""));
}

#[test]
fn the_schema_flag_prints_the_front_matter_schema_for_editors() {
    let p = Project::new();
    let (code, out) = p.validate(&["--schema", "frontmatter"]);
    assert_eq!(code, 0);
    assert_eq!(out, FRONTMATTER_SCHEMA);
    let json: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert!(
        json["$id"]
            .as_str()
            .unwrap()
            .ends_with("/frontmatter.schema.json")
    );
}

#[test]
fn a_document_that_is_not_utf8_makes_the_check_incomplete() {
    let p = Project::new();
    p.write("slopvac.toml", "schema_version = 3\n");
    fs::write(p.root().join("a.md"), [0x23, 0xff, 0xfe, 0x0a]).unwrap();
    let (code, out) = p.validate(&["a.md"]);
    assert_eq!(code, 2);
    assert!(
        out.contains("error[config-io]: cannot read a.md: not valid UTF-8"),
        "{out}"
    );
}

#[test]
fn a_path_that_does_not_exist_makes_the_check_incomplete() {
    let p = Project::new();
    p.write("slopvac.toml", "schema_version = 3\n");
    let (code, out) = p.validate(&["nope.md"]);
    assert_eq!(code, 2);
    assert!(
        out.contains("error[config-io]: cannot read nope.md: no such file"),
        "{out}"
    );
}

#[test]
fn a_missing_nested_path_is_shown_with_forward_slashes() {
    let p = Project::new();
    p.write("slopvac.toml", "schema_version = 3\n");
    // Native separators, so on Windows the argument is `docs\nope.md`.
    let arg = std::path::Path::new("docs").join("nope.md");
    let (code, out) = p.validate(&[arg.to_str().unwrap()]);
    assert_eq!(code, 2);
    assert!(
        out.contains("error[config-io]: cannot read docs/nope.md: no such file"),
        "{out}"
    );
}

#[cfg(windows)]
#[test]
fn a_drive_relative_path_keeps_its_native_spelling() {
    let p = Project::new();
    p.write("slopvac.toml", "schema_version = 3\n");
    // A drive other than the project's, so the path can't be made relative to it.
    let (code, out) = p.validate(&["Z:nope.md"]);
    assert_eq!(code, 2);
    assert!(out.contains("cannot read Z:nope.md:"), "{out}");
}

#[cfg(unix)]
#[test]
fn a_directory_that_cannot_be_read_makes_the_check_incomplete() {
    use std::os::unix::fs::PermissionsExt;
    let p = Project::new();
    p.write("slopvac.toml", "schema_version = 3\n");
    p.write("docs/ok.md", "text\n");
    p.write("docs/locked/hidden.md", "text\n");
    let locked = p.root().join("docs/locked");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let (code, out) = p.validate(&["docs"]);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(code, 2, "{out}");
    assert!(
        out.contains("error[config-io]: cannot read inside docs"),
        "{out}"
    );
}

#[test]
fn every_distinct_config_gets_its_terms_files_checked_once() {
    let p = Project::new();
    p.write("slopvac.toml", "schema_version = 3\n");
    p.write(
        "pkg/slopvac.toml",
        "schema_version = 3\n\n[terms]\nblocklists = [\"words.toml\"]\n",
    );
    p.write("pkg/a.md", "text\n");
    p.write("pkg/b.md", "text\n");
    p.write("other/c.md", "text\n");
    let (code, out) = p.validate(&["pkg", "other"]);
    assert_eq!(code, 1, "{out}");
    assert_eq!(
        out.matches("`terms.blocklists` names `words.toml`, which is not a file")
            .count(),
        1,
        "{out}"
    );
}

#[test]
fn the_schema_flag_prints_the_config_schema_for_editors() {
    let p = Project::new();
    let (code, out) = p.validate(&["--schema", "config"]);
    assert_eq!(code, 0);
    assert_eq!(out, CONFIG_SCHEMA);
    let json: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert!(
        json["$id"]
            .as_str()
            .unwrap()
            .ends_with("/config.schema.json")
    );
}

#[test]
fn a_missing_config_is_reported_with_its_code_and_the_path_as_typed() {
    let p = Project::new();
    let (code, out) = p.validate(&["--config", "conf/team.toml"]);
    assert_eq!(code, 2);
    assert!(
        out.starts_with("error[config-io]: cannot read conf/team.toml: no such file\n"),
        "{out}"
    );
    assert!(!out.contains(p.root().to_str().unwrap()), "{out}");
}

#[test]
fn a_document_one_byte_over_the_cap_is_incomplete_with_its_code() {
    let p = Project::new();
    p.write("slopvac.toml", "schema_version = 3\n");
    let big = p.root().join("big.md");
    fs::File::create(&big)
        .unwrap()
        .set_len(slopvac_config::MAX_DOCUMENT_BYTES + 1)
        .unwrap();
    let (code, out) = p.validate(&["big.md"]);
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("error[document-too-large]"), "{out}");
}
