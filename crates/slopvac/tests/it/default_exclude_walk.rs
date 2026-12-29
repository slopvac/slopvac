//! The built-in directories of the default `exclude` list as `lint <dir>` and `validate <dir>`
//! walk them: a config that re-includes one governs the walk below it, the built-in list
//! applies once, and the exclusions of the enclosing configs stay cumulative
//! (`docs/contract/config.md`, section 4).
#![allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use rstest::rstest;
use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

/// One line of prose with several slop-lexicon words, so the document has findings.
const SLOPPY: &str = "# Title\n\nWe leverage a robust, seamless solution to delve into the data.\n";
const CLEAN: &str = "# Title\n\nThe cat sat on the mat.\n";

fn write(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// A repository root: `.git` ends the search for a config above it.
fn repository() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join(".git")).unwrap();
    dir
}

fn slopvac(dir: &Path) -> Command {
    Command::new(cargo_bin!("slopvac"))
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("SLOPVAC_OFFLINE", "1")
}

/// What `lint <args> --format json` reported: its exit code, and each linted document with
/// the number of its findings, sorted by path.
fn lint(dir: &Path, args: &[&str]) -> (Option<i32>, Vec<(String, usize)>) {
    let out = slopvac(dir)
        .arg("lint")
        .args(args)
        .args(["--format", "json"])
        .output()
        .unwrap();
    let report: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    let mut docs: Vec<(String, usize)> = report["documents"]
        .as_array()
        .unwrap_or_else(|| panic!("no documents: {out:?}"))
        .iter()
        .map(|d| {
            let path = d["path"].as_str().unwrap();
            (
                path.strip_prefix("./").unwrap_or(path).to_owned(),
                d["findings"].as_array().map_or(0, Vec::len),
            )
        })
        .collect();
    docs.sort();
    (out.status.code(), docs)
}

/// The paths of the documents of `lint`, without their finding counts.
fn paths(docs: &[(String, usize)]) -> Vec<&str> {
    docs.iter().map(|(p, _)| p.as_str()).collect()
}

/// What `validate <args>` reported: its exit code and the paths of its `-->` locations.
fn validate(dir: &Path, args: &[&str]) -> (Option<i32>, BTreeSet<String>) {
    let out = slopvac(dir).arg("validate").args(args).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    let reported = text
        .lines()
        .filter_map(|l| l.trim_start().strip_prefix("--> "))
        .filter_map(|l| l.split(':').next())
        .map(|p| p.strip_prefix("./").unwrap_or(p).to_owned())
        .collect();
    (out.status.code(), reported)
}

/// A nested config's `!vendor/` opens `pkg/vendor`, and the built-in list of the root config
/// does not drop its files again: the built-in list applies once. An exclusion that the root
/// config states itself still reaches them.
#[rstest]
#[case::root_without_exclude("schema_version = 3\n", true)]
#[case::root_excludes_it("schema_version = 3\nexclude = [\"pkg/vendor/\"]\n", false)]
fn a_nested_re_inclusion_survives_the_built_in_list_of_the_root(
    #[case] root_config: &str,
    #[case] linted: bool,
) {
    let dir = repository();
    write(dir.path(), "slopvac.toml", root_config);
    write(
        dir.path(),
        "pkg/slopvac.toml",
        "schema_version = 3\nexclude = [\"!vendor/\"]\n",
    );
    write(dir.path(), "a.md", CLEAN);
    write(dir.path(), "pkg/vendor/doc.md", SLOPPY);
    let (code, docs) = lint(dir.path(), &["."]);
    if linted {
        assert_eq!(paths(&docs), ["a.md", "pkg/vendor/doc.md"], "{docs:?}");
        assert!(docs[1].1 > 0, "the planted finding is reported: {docs:?}");
        assert_eq!(code, Some(1), "{docs:?}");
    } else {
        assert_eq!(paths(&docs), ["a.md"], "{docs:?}");
        assert_eq!(code, Some(0), "{docs:?}");
    }
}

/// `--config` names the config that governs the walk: its `!vendor/` opens `vendor`, which
/// the nearest config would leave out. Without `--config` neither command reads it.
#[rstest]
#[case::with_config(true)]
#[case::nearest_config(false)]
fn the_config_named_with_config_governs_the_walk(#[case] explicit: bool) {
    let dir = repository();
    write(dir.path(), "slopvac.toml", "schema_version = 3\n");
    write(
        dir.path(),
        "audit.toml",
        "schema_version = 3\nexclude = [\"!vendor/\"]\n",
    );
    write(dir.path(), "a.md", CLEAN);
    write(dir.path(), "vendor/doc.md", SLOPPY);
    write(
        dir.path(),
        "vendor/bad.md",
        "<!-- slopvac: planted=code -->\nText.\n",
    );
    let args: &[&str] = if explicit {
        &["--config", "audit.toml", "."]
    } else {
        &["."]
    };

    let (_, docs) = lint(dir.path(), args);
    let (code, reported) = validate(dir.path(), args);
    if explicit {
        assert_eq!(
            paths(&docs),
            ["a.md", "vendor/bad.md", "vendor/doc.md"],
            "{docs:?}"
        );
        assert!(docs[2].1 > 0, "the planted finding is reported: {docs:?}");
        assert_eq!(code, Some(1), "{reported:?}");
        assert_eq!(
            reported,
            BTreeSet::from(["vendor/bad.md".to_owned()]),
            "validate"
        );
    } else {
        assert_eq!(paths(&docs), ["a.md"], "{docs:?}");
        assert_eq!(code, Some(0), "{reported:?}");
        assert!(reported.is_empty(), "validate: {reported:?}");
    }
}

/// `!vendor/` brings back the files of `vendor` and of no other built-in directory, though
/// the walk opens them all: the full `exclude` matcher drops the rest.
#[test]
fn a_negated_built_in_directory_brings_back_only_its_own_files() {
    let dir = repository();
    write(
        dir.path(),
        "slopvac.toml",
        "schema_version = 3\nexclude = [\"!vendor/\"]\n",
    );
    for name in [
        "node_modules",
        "apm_modules",
        ".venv",
        "venv",
        "dist",
        "build",
        "vendor",
        "target",
        "__pycache__",
        "docs",
    ] {
        write(dir.path(), &format!("{name}/a.md"), CLEAN);
    }
    let (code, docs) = lint(dir.path(), &["."]);
    assert_eq!(paths(&docs), ["docs/a.md", "vendor/a.md"], "{docs:?}");
    assert_eq!(code, Some(0));
}

/// A pattern whose first component starts with `#` is a literal name to the `exclude`
/// matcher, so the walk of the directory selects the document that naming it selects.
#[rstest]
#[case::named("#docs/vendor/doc.md")]
#[case::walked(".")]
fn a_directory_walk_selects_what_naming_the_file_selects_under_a_hash_prefix(#[case] target: &str) {
    let dir = repository();
    write(
        dir.path(),
        "slopvac.toml",
        "schema_version = 3\nexclude = [\"!#docs/vendor/\"]\n",
    );
    write(dir.path(), "#docs/vendor/doc.md", CLEAN);
    let (_, docs) = lint(dir.path(), &[target]);
    assert_eq!(paths(&docs), ["#docs/vendor/doc.md"], "{docs:?}");
}

/// A named file and a directory walk meet the built-in list at different points. The walk
/// leaves `vendor/b.md` and `CHANGELOG.md` out without a word. A named `vendor/a.md` is not
/// walked: without a config or under one, the built-in list leaves it out with an
/// `input-excluded` notice.
#[rstest]
#[case::no_config(
    None,
    &["docs/a.md"],
    &["vendor/a.md: not checked, the `exclude` pattern `**/vendor/**` covers it"]
)]
#[case::config(
    Some("schema_version = 3\n"),
    &["docs/a.md"],
    &["vendor/a.md: not checked, the `exclude` pattern `**/vendor/**` covers it"]
)]
fn a_named_file_and_a_walked_directory_meet_the_built_in_list_apart(
    #[case] config: Option<&str>,
    #[case] linted: &[&str],
    #[case] notices: &[&str],
) {
    let dir = repository();
    if let Some(config) = config {
        write(dir.path(), "slopvac.toml", config);
    }
    for rel in ["vendor/a.md", "vendor/b.md", "CHANGELOG.md", "docs/a.md"] {
        write(dir.path(), rel, CLEAN);
    }
    let out = slopvac(dir.path())
        .args(["lint", "vendor/a.md", ".", "--format", "json"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let mut docs: Vec<&str> = report["documents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["path"].as_str().unwrap())
        .collect();
    docs.sort_unstable();
    assert_eq!(docs, linted);
    let excluded: Vec<&str> = report["notices"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|n| n["code"] == "input-excluded")
        .map(|n| n["message"].as_str().unwrap())
        .collect();
    assert_eq!(excluded, notices);
}

/// The built-in list of an enclosing config still covers a nested config that sits in one of
/// its built-in directories: the enclosing config governs the walk down to it.
#[test]
fn a_nested_config_inside_a_built_in_directory_stays_excluded() {
    let dir = repository();
    write(dir.path(), "slopvac.toml", "schema_version = 3\n");
    write(
        dir.path(),
        "vendor/pkg/slopvac.toml",
        "schema_version = 3\n",
    );
    write(dir.path(), "vendor/pkg/doc.md", CLEAN);
    let out = slopvac(dir.path())
        .args(["lint", "vendor/pkg/doc.md", "--format", "json"])
        .output()
        .unwrap();
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        report["documents"].as_array().map(Vec::len),
        Some(0),
        "{report}"
    );
    let excluded: Vec<&str> = report["notices"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|n| n["code"] == "input-excluded")
        .map(|n| n["message"].as_str().unwrap())
        .collect();
    assert_eq!(
        excluded,
        ["vendor/pkg/doc.md: not checked, the `exclude` pattern `**/vendor/**` covers it"]
    );
}

/// An enclosing config that re-includes one file of a built-in directory keeps that file in
/// the run under a nested config there, named or walked: the built-in list of the enclosing
/// config covers the nested config's directory, and the special case for a nested config
/// inside a built-in directory does not widen what the enclosing list states. The sibling
/// file stays out.
#[rstest]
#[case::named("vendor/pkg/doc.md")]
#[case::walked(".")]
fn an_enclosing_re_inclusion_reaches_a_nested_config(#[case] target: &str) {
    let dir = repository();
    write(
        dir.path(),
        "slopvac.toml",
        "schema_version = 3\nexclude = [\"!vendor/pkg/doc.md\"]\n",
    );
    write(
        dir.path(),
        "vendor/pkg/slopvac.toml",
        "schema_version = 3\n",
    );
    write(dir.path(), "vendor/pkg/doc.md", CLEAN);
    write(dir.path(), "vendor/pkg/other.md", CLEAN);
    let (code, docs) = lint(dir.path(), &[target]);
    assert_eq!(paths(&docs), ["vendor/pkg/doc.md"], "{docs:?}");
    assert_eq!(code, Some(0));
}

/// A pattern component that ends in whitespace keeps it inside the pattern, as the `exclude`
/// matcher reads it: `!docs /vendor/` re-includes the directory `docs /vendor`, so a walk of
/// the tree reports what naming the files reports, in `lint` and in `validate`.
#[rstest]
#[case::named(&["docs /vendor/doc.md", "docs /vendor/bad.md"])]
#[case::walked(&["."])]
fn a_directory_walk_selects_what_naming_the_files_selects_under_a_trailing_space(
    #[case] targets: &[&str],
) {
    let dir = repository();
    write(
        dir.path(),
        "slopvac.toml",
        "schema_version = 3\nexclude = [\"!docs /vendor/\"]\n",
    );
    write(dir.path(), "docs /vendor/doc.md", SLOPPY);
    write(
        dir.path(),
        "docs /vendor/bad.md",
        "<!-- slopvac: planted=code -->\nText.\n",
    );

    let (code, docs) = lint(dir.path(), targets);
    assert_eq!(
        paths(&docs),
        ["docs /vendor/bad.md", "docs /vendor/doc.md"],
        "{docs:?}"
    );
    assert!(docs[1].1 > 0, "the planted finding is reported: {docs:?}");
    // The invalid directive makes the run incomplete.
    assert_eq!(code, Some(2), "{docs:?}");

    let (code, reported) = validate(dir.path(), targets);
    assert_eq!(
        reported,
        BTreeSet::from(["docs /vendor/bad.md".to_owned()]),
        "validate"
    );
    assert_eq!(code, Some(1), "{reported:?}");
}

/// Without a `slopvac.toml` the built-in list selects what an empty config selects
/// (`docs/contract/config.md`, section 4): for a walk of `vendor`, and for a named file below a
/// nested repository or the home directory under `vendor`, where the walk up for a config ends
/// (section 2, rule 3).
///
/// PR-justified: two binary runs a case, about 1.5 s under the `ci` profile. A break lets a
/// lint without a config skip a file and exit 0, which the run does not report as a failure.
#[rstest]
#[case::walked_vendor("vendor", "slopvac.toml", None, None, &[])]
#[case::nested_repository(
    "vendor/nested/notes.md",
    "vendor/nested/slopvac.toml",
    Some("vendor/nested/.git"),
    None,
    &["vendor/nested/notes.md"]
)]
#[case::below_home(
    "vendor/nested/notes.md",
    "vendor/nested/slopvac.toml",
    None,
    Some("vendor/nested"),
    &["vendor/nested/notes.md"]
)]
fn without_a_config_lint_reports_what_an_empty_config_reports(
    #[case] target: &str,
    #[case] config: &str,
    #[case] git_file: Option<&str>,
    #[case] home: Option<&str>,
    #[case] linted: &[&str],
) {
    let dir = repository();
    write(dir.path(), "vendor/nested/notes.md", SLOPPY);
    if let Some(git_file) = git_file {
        write(dir.path(), git_file, "gitdir: elsewhere\n");
    }
    let report = || {
        let mut command = slopvac(dir.path());
        if let Some(home) = home {
            command = command.env("HOME", dir.path().join(home));
        }
        let out = command
            .args(["lint", "--format", "json", target])
            .output()
            .unwrap();
        let report: Value = serde_json::from_slice(&out.stdout).unwrap();
        let mut documents = report["documents"].as_array().unwrap().clone();
        // The one field that has to differ: it names the config file.
        for document in &mut documents {
            document.as_object_mut().unwrap().remove("config_sources");
        }
        (
            out.status.code(),
            documents,
            report["notices"].as_array().unwrap().clone(),
        )
    };
    let without_config = report();
    write(dir.path(), config, "schema_version = 3\n");
    assert_eq!(without_config, report());

    let (_, documents, notices) = without_config;
    let paths: Vec<&str> = documents
        .iter()
        .map(|d| d["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, linted, "{documents:?}");
    assert!(
        documents
            .iter()
            .all(|d| !d["findings"].as_array().unwrap().is_empty()),
        "{documents:?}"
    );
    // A named directory that checks no file says why: the built-in exclude covers it.
    let excluded: Vec<(&str, &str)> = notices
        .iter()
        .map(|n| (n["code"].as_str().unwrap(), n["path"].as_str().unwrap()))
        .collect();
    let want: &[(&str, &str)] = if linted.is_empty() {
        &[("input-excluded", target)]
    } else {
        &[]
    };
    assert_eq!(excluded, want, "{notices:?}");
}

/// `--explain-config` leaves a named file under `vendor/` out of `inputs`, with a config or
/// without one.
#[rstest]
#[case::no_config(None)]
#[case::empty_config(Some("schema_version = 3\n"))]
fn explain_config_leaves_out_a_named_default_excluded_file(#[case] config: Option<&str>) {
    let dir = repository();
    if let Some(text) = config {
        write(dir.path(), "slopvac.toml", text);
    }
    write(dir.path(), "vendor/a.md", SLOPPY);

    let out = slopvac(dir.path())
        .args([
            "lint",
            "--explain-config",
            "--format",
            "json",
            "vendor/a.md",
        ])
        .output()
        .unwrap();
    let explained: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(explained["inputs"], serde_json::json!([]), "{explained}");
    assert_eq!(out.status.code(), Some(0), "{explained}");
}

/// Without a config a file outside the request root is not matched against the built-in
/// list by its absolute path.
#[test]
fn without_a_config_a_path_outside_the_root_stays_linted() {
    let dir = repository();
    let outer = tempfile::tempdir().unwrap();
    write(outer.path(), "vendor/b.md", SLOPPY);
    let target = outer.path().join("vendor/b.md");
    let (_, docs) = lint(dir.path(), &[target.to_str().unwrap()]);
    assert_eq!(docs.len(), 1, "{docs:?}");
}
