//! `lint --mode code-comments` reads the comments of source files and TOML files through the
//! engine (`docs/contract/policies.md`, 3.5). A rule that is on by default and cannot read
//! comments goes into the `info` notice `comment-rules-not-run`, and the run stays complete.
//! A rule that a config `rules` entry names and that cannot run makes the run incomplete.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::fs;

use rstest::rstest;
use serde_json::{Value, json};
use snapbox::cmd::{Command, cargo_bin};

/// A project config with no setting. No core rule limits its genres, so the genre of a file does
/// not change which rules run.
const CONFIG: &str = "schema_version = 3\n";

const CLEAN: &str = "// Parse the input.\nfn main() {}\n";

/// The default rules that read no comment, sorted: the rules of
/// kind metric, structure and vocabulary in `crates/slopvac-plugin-loader/core/categories`
/// and no capitalization rule that checks the sentence style. The term-casing rule
/// `core:terms.casing` reads comments, so it is not listed. The STE rules ship off, so none of
/// them is listed.
const NOT_RUN_BY_DEFAULT: [&str; 14] = [
    "core:ai-tells-content-shape.adjective-per-noun-spray",
    "core:ai-tells-formatting.bold-spray",
    "core:ai-tells-formatting.em-dash-density",
    "core:ai-tells-formatting.heading-hierarchy",
    "core:ai-tells-formatting.inline-header-list",
    "core:ai-tells-structure.blanket-universal-density",
    "core:diagram.label-run-on",
    "core:diagram.label-title-plus-gloss",
    "core:diagram.meta-reference",
    "core:diagram.note-long",
    "core:diagram.prose-restates-labels",
    "core:prose-craft.sentence-length",
    "core:prose-discipline.run-on",
    "core:prose-format.prose-block",
];

/// Lint `file` (relative to a fresh project with `config`) and return the exit code and report.
fn lint(config: &str, file: &str, source: &str) -> (Option<i32>, Value) {
    let out = run_lint(config, file, source, "json");
    let report = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("a JSON report ({e}): {out:?}"));
    (out.status.code(), report)
}

/// Run `lint --mode code-comments --format <format>` on `file` in a fresh project.
fn run_lint(config: &str, file: &str, source: &str, format: &str) -> std::process::Output {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("slopvac.toml"), config).expect("write config");
    let path = dir.path().join(file);
    fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    fs::write(&path, source).expect("write source");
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
        .current_dir(dir.path())
        .args(["lint", "--mode", "code-comments", "--format", format, file])
        .output()
        .expect("run")
}

/// The `(code, level, data.rules)` of each `unchecked` notice of the first document.
fn unchecked(report: &Value) -> Vec<(String, String, Value)> {
    report["documents"][0]["unchecked"]
        .as_array()
        .expect("unchecked")
        .iter()
        .map(|n| {
            (
                n["code"].as_str().expect("code").to_owned(),
                n["level"].as_str().expect("level").to_owned(),
                n["data"]["rules"].clone(),
            )
        })
        .collect()
}

#[rstest]
#[case::rust("src/a.rs", CLEAN)]
#[case::toml("src/a.toml", "# Name of the package.\nname = \"a\"\n")]
fn a_clean_comment_passes_and_lists_the_rules_that_read_no_comment(
    #[case] file: &str,
    #[case] source: &str,
) {
    let (code, report) = lint(CONFIG, file, source);
    assert_eq!(code, Some(0), "{report}");
    assert_eq!(
        unchecked(&report),
        [(
            "comment-rules-not-run".to_owned(),
            "info".to_owned(),
            json!(NOT_RUN_BY_DEFAULT)
        )]
    );
}

#[test]
fn a_rule_named_in_config_that_reads_no_comment_makes_the_run_incomplete() {
    let config = format!("{CONFIG}\n[rules]\n\"core:prose-craft.sentence-length\" = \"warning\"\n");
    let (code, report) = lint(&config, "src/a.rs", CLEAN);
    assert_eq!(code, Some(2), "{report}");
    let notices = unchecked(&report);
    let named: Vec<_> = notices
        .iter()
        .filter(|(code, ..)| code == "comment-rule-named-not-run")
        .collect();
    assert_eq!(
        named,
        [&(
            "comment-rule-named-not-run".to_owned(),
            "warning".to_owned(),
            json!(["core:prose-craft.sentence-length"])
        )]
    );
}

#[test]
fn a_category_option_alone_names_no_rule() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("slopvac.toml"), CONFIG).expect("write config");
    fs::create_dir_all(dir.path().join("src")).expect("mkdir");
    fs::write(dir.path().join("src/a.rs"), CLEAN).expect("write source");
    let out = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir.path())
        .args([
            "lint",
            "--mode",
            "code-comments",
            "--format",
            "json",
            "--category",
            "prose-craft",
            "src/a.rs",
        ])
        .output()
        .expect("run");
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let report: Value = serde_json::from_slice(&out.stdout).expect("a JSON report");
    assert_eq!(
        unchecked(&report)
            .iter()
            .map(|n| n.0.as_str())
            .collect::<Vec<_>>(),
        ["comment-rules-not-run"],
        "{report}"
    );
}

mod compat {
    mod preserve {
        use super::super::*;

        /// Compat: behavior:code-comments-mode
        #[rstest]
        #[case::rust("src/a.rs", "// A silver bullet for parsing.\nfn main() {}\n")]
        #[case::toml("src/a.toml", "# A silver bullet for parsing.\nname = \"a\"\n")]
        fn a_comment_finding_over_the_gate_fails_the_run(#[case] file: &str, #[case] source: &str) {
            let (code, report) = lint(CONFIG, file, source);
            assert_eq!(code, Some(1), "{report}");
            let rules: Vec<&str> = report["documents"][0]["findings"]
                .as_array()
                .expect("findings")
                .iter()
                .map(|f| f["rule_id"].as_str().expect("rule_id"))
                .collect();
            assert_eq!(rules, ["core:orwell.stale-figure"], "{report}");
        }
    }
}

/// A comment-mode finding in a language that is not fix-safe is reported with no fix: the JSON
/// report carries none, and the Reviewdog stream carries no suggestion for it. The same text
/// in a Markdown file does.
#[rstest]
#[case::rust("src/a.rs", "// We cache it in order to save time.\nfn main() {}\n")]
#[case::c("a.c", "// We cache it in order to save time.\nint main(void) {}\n")]
#[case::proto("a.proto", "// We cache it in order to save time.\nmessage M {}\n")]
fn heavy_a_comment_finding_carries_no_fix_or_suggestion(#[case] file: &str, #[case] source: &str) {
    let (_, report) = lint(CONFIG, file, source);
    let found = wordiness(&report);
    assert!(found.get("fix").is_none_or(Value::is_null), "{found:?}");

    let out = run_lint(CONFIG, file, source, "rdjsonl");
    let stream = diagnostics(&out.stdout);
    wordiness_diagnostic(&stream);
    for diagnostic in &stream {
        assert!(diagnostic.get("suggestions").is_none(), "{diagnostic:?}");
    }
}

/// Each diagnostic of an rdjsonl stream.
fn diagnostics(stream: &[u8]) -> Vec<Value> {
    std::str::from_utf8(stream)
        .expect("utf-8")
        .lines()
        .map(|line| serde_json::from_str(line).expect("json line"))
        .collect()
}

/// The one `wordiness` diagnostic of an rdjsonl stream. Another rule can match the same
/// words, so a check of its suggestion selects it by rule id.
fn wordiness_diagnostic(stream: &[Value]) -> &Value {
    let found: Vec<&Value> = stream
        .iter()
        .filter(|d| d["code"]["value"] == "core:prose-craft.wordiness")
        .collect();
    assert_eq!(found.len(), 1, "{found:?}");
    found.into_iter().next().expect("one diagnostic")
}

/// The one `wordiness` finding of the first document of `report`.
fn wordiness(report: &Value) -> Value {
    let findings = report["documents"][0]["findings"]
        .as_array()
        .expect("findings");
    let found: Vec<&Value> = findings
        .iter()
        .filter(|f| {
            f["rule_id"]
                .as_str()
                .is_some_and(|r| r.ends_with("wordiness"))
        })
        .collect();
    assert_eq!(found.len(), 1, "{findings:?}");
    found[0].clone()
}

/// Run `lint --mode code-comments --fix --format json` on `file` holding `source` in a fresh
/// project; return the exit code, the report and the file as `--fix` left it.
fn fix_file(file: &str, source: &str) -> (Option<i32>, Value, String) {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("slopvac.toml"), CONFIG).expect("write config");
    let path = dir.path().join(file);
    fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    fs::write(&path, source).expect("write source");
    let out = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir.path())
        .args([
            "lint",
            "--mode",
            "code-comments",
            "--fix",
            "--format",
            "json",
            file,
        ])
        .output()
        .expect("run");
    let report = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("a JSON report ({e}): {out:?}"));
    let fixed = fs::read_to_string(&path).expect("read");
    (out.status.code(), report, fixed)
}

/// The rule ids of the findings of the first document of `report`, each with whether it
/// carries a fix, and the codes of its notices.
fn findings_and_notices(report: &Value) -> (Vec<(String, bool)>, Vec<String>) {
    let findings = report["documents"][0]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .map(|f| {
            (
                f["rule_id"].as_str().expect("rule id").to_owned(),
                !f["fix"].is_null(),
            )
        })
        .collect();
    let notices = report["notices"]
        .as_array()
        .expect("notices")
        .iter()
        .map(|n| n["code"].as_str().expect("code").to_owned())
        .collect();
    (findings, notices)
}

/// The exit code of a complete run with `report`: 0 when its gate passed, 1 when it failed.
/// A run that exits 2 fails this.
fn gate_code(report: &Value) -> i32 {
    i32::from(report["summary"]["passed"] != json!(true))
}

/// `--fix` writes the fix of a listed core rule into a Go comment and changes nothing else,
/// then reports the fixed file: the version finding is gone.
#[test]
fn a_listed_core_fix_is_written_to_a_go_comment() {
    let source = "package a\n\n// Read the older version.\nfunc F() {}\n";
    let (code, report, fixed) = fix_file("a.go", source);
    assert_eq!(fixed, source.replace("older", "earlier"));
    let (findings, notices) = findings_and_notices(&report);
    assert!(
        !findings
            .iter()
            .any(|(id, _)| id == "core:prose-craft.versions"),
        "{findings:?}"
    );
    assert_eq!(notices, Vec::<String>::new());
    assert_eq!(code, Some(gate_code(&report)), "{findings:?}");
}

/// A Rust comment gets no fix, not even from a listed core rule: the version finding
/// reports with no fix, the file keeps every byte under `--fix`, and the run is complete.
/// The lint report contract keeps Rust comments out of `--fix` in this release
/// (slopvac-suh3.1).
#[test]
fn a_rust_comment_keeps_every_byte_under_fix() {
    let source = "// Read the older version.\nfn main() {}\n";
    let (code, report, fixed) = fix_file("src/a.rs", source);
    assert_eq!(fixed, source);
    let (findings, notices) = findings_and_notices(&report);
    assert_eq!(findings, [("core:prose-craft.versions".to_owned(), false)]);
    assert_eq!(notices, Vec::<String>::new());
    assert_eq!(code, Some(gate_code(&report)));
}

/// The fix of an unlisted core rule stays out of a comment: the finding reports with no fix,
/// the file keeps every byte, and the run is complete.
#[rstest]
#[case::rust("src/a.rs", "// Utilize it.\nfn main() {}\n")]
#[case::go("a.go", "package a\n\n// Utilize it.\nfunc F() {}\n")]
fn an_unlisted_core_fix_is_not_written(#[case] file: &str, #[case] source: &str) {
    let (code, report, fixed) = fix_file(file, source);
    assert_eq!(fixed, source);
    let (findings, notices) = findings_and_notices(&report);
    assert_eq!(findings, [("core:prose-craft.wordiness".to_owned(), false)]);
    assert_eq!(notices, Vec::<String>::new());
    assert_eq!(code, Some(gate_code(&report)));
}

/// A Go file with a lone CR keeps every byte under `--fix`, and the report says why with
/// `fix-comment-unverified`: `go` reads the `/*` after the CR as comment text.
#[test]
fn a_file_that_does_not_read_cleanly_keeps_every_byte() {
    let source =
        "package a\n\n// note\r/*\nfunc F() {}\n// */\n// Read the older version.\nfunc G() {}\n";
    let (code, report, fixed) = fix_file("a.go", source);
    assert_eq!(fixed, source);
    let (findings, notices) = findings_and_notices(&report);
    assert!(
        findings.contains(&("core:prose-craft.versions".to_owned(), false)),
        "{findings:?}"
    );
    assert_eq!(notices, ["fix-comment-unverified"]);
    assert_eq!(code, Some(gate_code(&report)));
}

/// The output that `go test` expects of an example is not prose: `--fix` leaves both forms of
/// it, on the `Output:` line and below it, and their findings carry no fix, while the doc
/// comment of each example is fixed. The example prints `newer version`, so a fix of the
/// expectation would fail it.
#[test]
fn the_expected_output_of_a_go_example_keeps_every_byte() {
    let source = "package a\n\nimport \"fmt\"\n\n\
        // ExampleF reads the older version.\nfunc ExampleF() {\n\
        \tfmt.Println(\"newer version\")\n\t// Output: newer version\n}\n\n\
        // ExampleG reads the older version.\nfunc ExampleG() {\n\
        \tfmt.Println(\"newer version\")\n\t// Output:\n\t// newer version\n}\n";
    let (code, report, fixed) = fix_file("a/example_test.go", source);
    assert_eq!(
        fixed,
        source.replace("reads the older", "reads the earlier")
    );
    let (findings, notices) = findings_and_notices(&report);
    let version = ("core:prose-craft.versions".to_owned(), false);
    let versions: Vec<_> = findings.iter().filter(|(id, _)| *id == version.0).collect();
    assert_eq!(versions, [&version, &version], "{findings:?}");
    assert!(findings.iter().all(|(_, fix)| !fix), "{findings:?}");
    assert_eq!(notices, Vec::<String>::new());
    assert_eq!(code, Some(gate_code(&report)));
}

/// A version fix in a Go comment keeps an "or": "older or newer than go1.22" names both
/// sides, and "and later" would say something else.
#[test]
fn a_version_fix_keeps_the_disjunction_of_a_go_comment() {
    let source = "package a\n\n// Report whether older or newer than go1.22.\nfunc F() {}\n";
    let (code, report, fixed) = fix_file("a.go", source);
    let comment = fixed.lines().nth(2).unwrap_or_default();
    assert!(
        comment.starts_with("// Report whether ") && comment.contains(" or "),
        "{fixed:?}"
    );
    assert!(!comment.contains(" and "), "{fixed:?}");
    assert_eq!(
        fixed.lines().filter(|l| *l != comment).collect::<Vec<_>>(),
        ["package a", "", "func F() {}"]
    );
    assert_eq!(code, Some(gate_code(&report)));
}

/// A version fix in a Go comment never turns an "or newer" or "or older" into an "and"
/// range: a digit before it need not be a version, and "shard 2 and earlier backups" says
/// something else. The finding reports with no fix, and `--fix` leaves every byte.
#[rstest]
#[case::numbered(
    "package a\n\n// On a cache miss, read from shard 2 or older backups.\nfunc F() {}\n"
)]
#[case::version("package a\n\n// Needs Node 18 or newer.\nfunc F() {}\n")]
fn heavy_a_version_disjunction_in_a_go_comment_is_not_fixed(#[case] source: &str) {
    let (_, report) = lint(CONFIG, "a.go", source);
    let (findings, _) = findings_and_notices(&report);
    let versions: Vec<_> = findings
        .iter()
        .filter(|(id, _)| id == "core:prose-craft.versions")
        .collect();
    assert_eq!(
        versions,
        [&("core:prose-craft.versions".to_owned(), false)],
        "{findings:?}"
    );
    let (code, report, fixed) = fix_file("a.go", source);
    assert_eq!(fixed, source);
    assert_eq!(code, Some(gate_code(&report)));
}

/// The contrast: a Markdown file with the same prose still carries a suggestion.
#[test]
fn the_same_prose_in_markdown_carries_a_suggestion() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("slopvac.toml"), CONFIG).expect("write config");
    fs::write(
        dir.path().join("a.md"),
        "We cache it in order to save time.\n",
    )
    .expect("write");
    let out = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir.path())
        .args(["lint", "--format", "rdjsonl", "a.md"])
        .output()
        .expect("run");
    let stream = diagnostics(&out.stdout);
    let found = wordiness_diagnostic(&stream);
    let texts: Vec<_> = found["suggestions"]
        .as_array()
        .expect("suggestions")
        .iter()
        .map(|suggestion| suggestion["text"].as_str())
        .collect();
    assert_eq!(texts, [Some("to")], "{found:?}");
}
