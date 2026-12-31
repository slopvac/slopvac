//! `[[genres]]` assignments in `slopvac.toml` reach the engine: each document gets the genre
//! its path selects, and the genre sets the level of `docs-discipline.history-internal-reference`
//! (`docs/contract/config.md`, `docs/contract/plugins.md` section 4).
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::fs;

use assert_cmd::Command;
use serde_json::Value;

use crate::support;

const HISTORY: &str = "# Notes\n\nWe refactored the parser.\n";

const CONFIG: &str = r#"schema_version = 3

[[genres]]
files = ["guide/**"]
genre = "consumer"

[[genres]]
files = ["notes/**"]
genre = "internal"

[[genres]]
files = ["log/**", "!log/keep/**"]
genre = "change-comms"
"#;

fn slopvac() -> Command {
    let mut cmd = Command::cargo_bin("slopvac").expect("binary builds");
    // Tests stay off the network: the update notice may refresh its cache after lint, doctor and prime.
    cmd.env("SLOPVAC_NO_UPDATE_CHECK", "1");
    cmd.current_dir(support::neutral_dir());
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
    ] {
        cmd.env_remove(var);
    }
    cmd.env("NO_COLOR", "1");
    cmd
}

fn document<'a>(report: &'a Value, suffix: &str) -> &'a Value {
    report["documents"]
        .as_array()
        .expect("documents")
        .iter()
        .find(|d| d["path"].as_str().is_some_and(|p| p.ends_with(suffix)))
        .unwrap_or_else(|| panic!("no document ends with {suffix}: {report}"))
}

fn history_levels(document: &Value) -> Vec<String> {
    document["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .filter(|f| f["rule_id"] == "core:docs-discipline.history-internal-reference")
        .map(|f| f["severity"].as_str().expect("severity").to_owned())
        .collect()
}

#[test]
fn genres_blocks_choose_the_genre_and_level_of_each_document() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("slopvac.toml"), CONFIG).expect("write config");
    for rel in [
        "guide/a.md",
        "notes/b.md",
        "log/c.md",
        "log/keep/d.md",
        "reference/e.md",
    ] {
        let path = dir.path().join(rel);
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        fs::write(path, HISTORY).expect("write document");
    }
    let out = slopvac()
        .args(["lint", "--format", "json"])
        .arg(dir.path())
        .output()
        .expect("run");
    let report: Value = serde_json::from_slice(&out.stdout).expect("a JSON report");

    // (document, genre, source, the path-glob evidence that names the matching block)
    let assigned: [(&str, &str, &str, &[&str]); 3] = [
        (
            "a.md",
            "consumer",
            "`[[genres]]` block 0 matches `guide/a.md`",
            &["warning"],
        ),
        (
            "b.md",
            "internal",
            "`[[genres]]` block 1 matches `notes/b.md`",
            &["suggestion"],
        ),
        (
            "c.md",
            "change-comms",
            "`[[genres]]` block 2 matches `log/c.md`",
            &[],
        ),
    ];
    for (suffix, genre, detail, levels) in assigned {
        let doc = document(&report, suffix);
        assert_eq!(doc["genre"]["id"], genre, "{suffix}: {doc}");
        assert_eq!(doc["genre"]["source"], "explicit", "{suffix}: {doc}");
        assert_eq!(doc["genre"]["reasons"][0]["signal"], "path-glob", "{doc}");
        assert_eq!(doc["genre"]["reasons"][0]["detail"], detail, "{doc}");
        assert_eq!(history_levels(doc), levels, "{suffix}: {doc}");
    }
    // The negated pattern frees this file from block 2, so no assignment names it and no
    // genre reaches its threshold: the registry default applies.
    let freed = document(&report, "d.md");
    assert_eq!(freed["genre"]["id"], "consumer", "{freed}");
    assert_eq!(freed["genre"]["source"], "default", "{freed}");
    // No block selects this file, so its path is detected as a reference page.
    let unassigned = document(&report, "e.md");
    assert_eq!(unassigned["genre"]["id"], "reference", "{unassigned}");
    assert_eq!(unassigned["genre"]["source"], "detected", "{unassigned}");
}

/// Lint a project with `config` and one document `notes/n.md`, which `CONFIG`-style blocks
/// assign to `internal`. Returns the exit code and the report.
fn lint_note(config: &str, text: &str) -> (Option<i32>, Value) {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("slopvac.toml"), config).expect("write config");
    let path = dir.path().join("notes/n.md");
    fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    fs::write(path, text).expect("write document");
    let out = slopvac()
        .args(["lint", "--format", "json"])
        .arg(dir.path())
        .output()
        .expect("run");
    let report = serde_json::from_slice(&out.stdout).expect("a JSON report");
    (out.status.code(), report)
}

const ASSIGNED: &str =
    "schema_version = 3\n\n[[genres]]\nfiles = [\"notes/**\"]\ngenre = \"internal\"\n";

/// A front-matter genre with the core prefix, such as `core:consumer`, names the built-in genre:
/// lint and `--explain-config` both report it by its bare id.
#[test]
fn a_qualified_core_front_matter_genre_is_reported_bare() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("slopvac.toml"), "schema_version = 3\n").expect("write config");
    fs::write(
        dir.path().join("n.md"),
        format!("---\nslopvac:\n  v: 3\n  genre: core:consumer\n---\n{HISTORY}"),
    )
    .expect("write document");
    for (args, list) in [
        (&["lint", "--format", "json", "n.md"][..], "documents"),
        (
            &["lint", "--explain-config", "--format", "json", "n.md"][..],
            "inputs",
        ),
    ] {
        let out = slopvac()
            .current_dir(dir.path())
            .args(args)
            .output()
            .expect("run");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_ne!(out.status.code(), Some(2), "{args:?}: {stderr}");
        let doc: Value = serde_json::from_slice(&out.stdout).expect("one JSON document");
        assert_eq!(doc[list][0]["genre"]["id"], "consumer", "{args:?}: {doc}");
    }
}

#[test]
fn a_top_level_genre_key_never_overrides_the_assignment() {
    let text = format!("---\ngenre: reference\n---\n{HISTORY}");
    let (_, report) = lint_note(ASSIGNED, &text);
    let doc = document(&report, "n.md");
    assert_eq!(doc["genre"]["id"], "internal", "{doc}");
    assert_eq!(doc["genre"]["source"], "explicit", "{doc}");
    assert_eq!(history_levels(doc), ["suggestion"], "{doc}");
}

#[test]
fn an_unknown_top_level_genre_key_does_not_fail_the_run() {
    let text = format!("---\ngenre: no-such-genre\n---\n{HISTORY}");
    let (code, report) = lint_note(ASSIGNED, &text);
    assert_ne!(code, Some(2), "{report}");
    assert_eq!(document(&report, "n.md")["genre"]["id"], "internal");
}

#[test]
fn a_disabled_front_matter_block_is_ignored() {
    let config = format!("{ASSIGNED}\n[frontmatter]\nenabled = false\n");
    let text = format!("---\nslopvac:\n  v: 3\n  genre: reference\n---\n{HISTORY}");
    let (_, report) = lint_note(&config, &text);
    let doc = document(&report, "n.md");
    assert_eq!(doc["genre"]["id"], "internal", "{doc}");
}

#[test]
fn an_allowed_slopvac_block_genre_wins_over_the_assignment() {
    let text = format!("---\nslopvac:\n  v: 3\n  genre: reference\n---\n{HISTORY}");
    let (_, report) = lint_note(ASSIGNED, &text);
    let doc = document(&report, "n.md");
    assert_eq!(doc["genre"]["id"], "reference", "{doc}");
    assert_eq!(doc["genre"]["source"], "explicit", "{doc}");
    assert_eq!(
        doc["genre"]["reasons"][0]["signal"], "front-matter",
        "{doc}"
    );
    assert_eq!(history_levels(doc), ["warning"], "{doc}");
}

/// The notices of a report whose code is `code`.
fn notices<'a>(report: &'a Value, code: &str) -> Vec<&'a Value> {
    report["notices"].as_array().map_or_else(Vec::new, |all| {
        all.iter().filter(|n| n["code"] == code).collect()
    })
}

#[test]
fn a_denied_genre_keeps_the_assignment_and_is_reported() {
    let config = format!("{ASSIGNED}\n[frontmatter]\nallow = [\"locale\"]\n");
    let text = format!("---\nslopvac:\n  v: 3\n  genre: reference\n---\n{HISTORY}");
    let (code, report) = lint_note(&config, &text);
    let doc = document(&report, "n.md");
    assert_eq!(doc["genre"]["id"], "internal", "{doc}");
    assert_eq!(doc["genre"]["reasons"][0]["signal"], "path-glob", "{doc}");
    assert_eq!(history_levels(doc), ["suggestion"], "{doc}");
    // The denied field is an error every time, and an error leaves the run incomplete.
    assert_eq!(code, Some(2), "{report}");
    let found = notices(&report, "config-frontmatter-field-denied");
    assert_eq!(found.len(), 1, "{report}");
    assert!(
        found[0]["path"]
            .as_str()
            .is_some_and(|p| p.ends_with("n.md"))
    );
    assert!(
        found[0]["message"]
            .as_str()
            .is_some_and(|m| m.contains("genre"))
    );
}

#[rstest::rstest]
#[case::missing_version("slopvac:\n  genre: reference\n", "config-missing-key")]
#[case::wrong_version("slopvac:\n  v: 2\n  genre: reference\n", "config-invalid-value")]
fn a_block_without_a_valid_version_keeps_the_assignment_and_is_reported(
    #[case] block: &str,
    #[case] error: &str,
) {
    let text = format!("---\n{block}---\n{HISTORY}");
    let (code, report) = lint_note(ASSIGNED, &text);
    assert_eq!(
        document(&report, "n.md")["genre"]["id"],
        "internal",
        "{report}"
    );
    assert_eq!(code, Some(2), "{report}");
    assert_eq!(notices(&report, error).len(), 1, "{report}");
}

#[test]
fn a_front_matter_genre_records_the_assignment_it_displaced() {
    let text = format!("---\nslopvac:\n  v: 3\n  genre: reference\n---\n{HISTORY}");
    let (_, report) = lint_note(ASSIGNED, &text);
    let reasons = &document(&report, "n.md")["genre"]["reasons"];
    assert_eq!(reasons[0]["signal"], "front-matter", "{reasons}");
    assert_eq!(reasons[1]["signal"], "path-glob", "{reasons}");
    assert_eq!(
        reasons[1]["detail"], "`[[genres]]` block 0 matches `notes/n.md`",
        "{reasons}"
    );
}

/// Lint a project with `config` and the document `notes/<name>` and return the raw output of
/// the run with `format`.
fn run_named_note(config: &str, name: &str, text: &str, format: &str) -> std::process::Output {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("slopvac.toml"), config).expect("write config");
    let path = dir.path().join("notes").join(name);
    fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    fs::write(path, text).expect("write document");
    slopvac()
        .args(["lint", "--format", format])
        .arg(dir.path())
        .output()
        .expect("run")
}

#[rstest::rstest]
#[case::plain_value("PRIVATE_SENTINEL")]
#[case::absolute_path("/Users/private-user/secret-project/notes")]
fn heavy_block_errors_never_echo_a_document_value(#[case] value: &str) {
    let config = format!("{ASSIGNED}\n[frontmatter]\nallow = [\"locale\"]\n");
    let text = format!("---\nslopvac:\n  v: 3\n  locale: {value}\n---\n{HISTORY}");
    for format in ["text", "json"] {
        let out = run_named_note(&config, "n.md", &text, format);
        assert_eq!(out.status.code(), Some(2), "{format}");
        let all = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            all.contains("config-"),
            "{format}: a code is reported: {all}"
        );
        assert!(!all.contains(value), "{format}: {all}");
        assert!(!all.contains("private-user"), "{format}: {all}");
    }
}

#[test]
fn a_hostile_file_name_is_escaped_in_the_block_error() {
    let config = format!("{ASSIGNED}\n[frontmatter]\nallow = [\"locale\"]\n");
    let text = format!("---\nslopvac:\n  v: 3\n  genre: reference\n---\n{HISTORY}");
    let out = run_named_note(&config, "bad\u{1b}[2Jname.md", &text, "json");
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("config-frontmatter-field-denied"),
        "{stderr}"
    );
    assert!(!stderr.contains('\u{1b}'), "{stderr:?}");
}

/// A key, map key or array index that the document wrote is its own data: the error shows the
/// schema-owned part of the key path and stops there.
#[rstest::rstest]
#[case::unknown_top_level_key("  PRIVATE_SENTINEL: true\n", "/slopvac")]
#[case::unknown_key_under_a_table(
    "  thresholds:\n    PRIVATE_SENTINEL: 1\n",
    "/slopvac/thresholds"
)]
#[case::map_key("  rules:\n    PRIVATE_SENTINEL: not-a-level\n", "/slopvac/rules")]
#[case::array_index(
    "  terms:\n    allow:\n      - fine\n      - PRIVATE_SENTINEL: 1\n",
    "/slopvac/terms/allow"
)]
#[case::key_the_schema_does_not_own_under_terms("  terms:\n    files: true\n", "/slopvac/terms")]
#[case::rule_threshold_key(
    "  rule_thresholds:\n    PRIVATE_SENTINEL: not-a-number\n",
    "/slopvac/rule_thresholds"
)]
fn heavy_block_errors_show_only_the_schema_owned_key_path(
    #[case] body: &str,
    #[case] pointer: &str,
) {
    let config = format!(
        "{ASSIGNED}\n[frontmatter]\nallow = [\"genre\", \"locale\", \"thresholds\", \"rules\", \"rule_thresholds\", \"terms\"]\n"
    );
    let text = format!("---\nslopvac:\n  v: 3\n{body}---\n{HISTORY}");
    for format in ["text", "json"] {
        let out = run_named_note(&config, "n.md", &text, format);
        assert_eq!(out.status.code(), Some(2), "{format}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        let all = format!("{}{stderr}", String::from_utf8_lossy(&out.stdout));
        assert!(!all.contains("PRIVATE_SENTINEL"), "{format}: {all}");
        assert!(
            stderr.lines().any(|l| l.ends_with(&format!(": {pointer}"))),
            "{format}: want a line ending in {pointer}: {stderr}"
        );
        assert!(
            !stderr.lines().any(|l| l.contains("files")),
            "{format}: the key `files` leaked: {stderr}"
        );
        if format == "json" {
            let report: Value = serde_json::from_slice(&out.stdout).expect("json report");
            let messages = report.to_string();
            assert!(!messages.contains("files"), "json: {messages}");
            assert!(
                messages.contains(&format!("{pointer}\"")),
                "json: want a message ending in {pointer}: {messages}"
            );
        }
    }
}

/// A malformed `--assign` option is refused with exit 2 by position, never by its text. The
/// public code stays `genre-failed`: `genre-assign-glob-invalid` and
/// `context-assign-missing-equals` are text IDs of the reason, not codes.
#[test]
fn a_malformed_assign_glob_is_refused_by_position_not_text() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("a.md"), "# A\n").expect("write");
    let run = |args: &[&str]| {
        let out = slopvac()
            .current_dir(dir.path())
            .args(["genre", "a.md"])
            .args(args)
            .output()
            .expect("runs");
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    for glob in ["/SENTINEL-ABS/{bad", "SENTINEL-REL/{bad"] {
        let (code, stdout, stderr) = run(&[
            "--assign",
            "ok/**=consumer",
            "--assign",
            &format!("{glob}=consumer"),
        ]);
        assert_eq!(
            (code, stdout.as_str(), stderr.as_str()),
            (
                Some(2),
                "",
                "error[genre-failed]: --assign 2: the glob is not a valid pattern\n"
            )
        );
    }
    let (code, stdout, stderr) = run(&["--assign", "/SENTINEL-ABS/no-equals"]);
    assert_eq!(
        (code, stdout.as_str(), stderr.as_str()),
        (
            Some(2),
            "",
            "error[genre-failed]: `--assign` 1 needs GLOB=GENRE\n"
        )
    );
}

/// `(rule, severity)` pairs of one document.
type Levels = Vec<(String, String)>;

/// The history and superseded-document findings of one document, as `(rule, severity)`.
fn history_findings(document: &Value) -> Levels {
    document["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .filter_map(|f| {
            let id = f["rule_id"]
                .as_str()?
                .strip_prefix("core:docs-discipline.")?;
            (id.starts_with("history-") || id.starts_with("superseded-document-")).then(|| {
                (
                    id.to_owned(),
                    f["severity"].as_str().expect("severity").to_owned(),
                )
            })
        })
        .collect()
}

/// A guide that declares `change-comms` in a `slopvac:` block turns the shipped history and
/// superseded-document rules off. The same guide with a top-level `genre:` key, which the CLI
/// ignores, stays a consumer document and keeps every rule at its shipped level.
#[test]
fn a_slopvac_block_change_comms_genre_turns_the_history_rules_off() {
    const GUIDE: &str = "## Summary\n\nThe loader previously read every file. \
        Timeouts apply to every call (PR 482). The v2 docs are superseded.\n\n\
        ## Testing\n\nRun the unit tests.\n";
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("slopvac.toml"), "schema_version = 3\n").expect("write config");
    let docs = dir.path().join("docs");
    fs::create_dir_all(&docs).expect("mkdir");
    fs::write(
        docs.join("declared.md"),
        format!("---\nslopvac:\n  v: 3\n  genre: change-comms\n---\n{GUIDE}"),
    )
    .expect("write document");
    fs::write(
        docs.join("bare.md"),
        format!("---\ngenre: change-comms\n---\n{GUIDE}"),
    )
    .expect("write document");
    let out = slopvac()
        .args(["lint", "--format", "json"])
        .arg(dir.path())
        .output()
        .expect("run");
    let report: Value = serde_json::from_slice(&out.stdout).expect("a JSON report");
    let got: Vec<(String, String, Levels)> = ["declared.md", "bare.md"]
        .into_iter()
        .map(|name| {
            let doc = document(&report, name);
            (
                doc["genre"]["id"].as_str().expect("genre").to_owned(),
                doc["genre"]["source"].as_str().expect("source").to_owned(),
                history_findings(doc),
            )
        })
        .collect();
    let shipped = [
        ("history-narration", "error"),
        ("history-internal-reference", "warning"),
        ("superseded-document-reference", "warning"),
    ]
    .map(|(r, s)| (r.to_owned(), s.to_owned()))
    .to_vec();
    assert_eq!(
        got,
        vec![
            ("change-comms".to_owned(), "explicit".to_owned(), vec![]),
            ("consumer".to_owned(), "default".to_owned(), shipped),
        ],
        "{report}"
    );
}

/// The Markdown parser decodes `&#10;` to a newline inside a heading. The upgrade signal still
/// sees `breaking changes` behind it, so the README stays consumer and keeps `history-narration`.
#[test]
fn an_encoded_newline_in_an_upgrading_and_breaking_changes_heading_stays_consumer() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(
        dir.path().join("README.md"),
        "# T\n\n## Installation\n\nPreviously the parser used a table.\n\n\
         ## Upgrading&#10;and breaking changes\n\nB.\n",
    )
    .expect("write document");

    let output = slopvac()
        .current_dir(dir.path())
        .args(["lint", "README.md", "--format", "json"])
        .output()
        .expect("lint runs");
    let report: Value = serde_json::from_slice(&output.stdout).expect("JSON report");

    let findings = document(&report, "README.md")["findings"]
        .as_array()
        .expect("findings");
    assert!(
        findings
            .iter()
            .any(|f| f["rule_id"] == "core:docs-discipline.history-narration"),
        "{report}"
    );
}
