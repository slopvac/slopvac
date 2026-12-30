//! `slopvac lint --fix` through the installed binary: safe substitutions are written back to
//! the file, the report describes the file as it is afterwards, and a file the engine will not
//! write stays as it was (compat rows `opt:lint:--fix`, `behavior:fix-safe-substitutions`;
//! policies.md 1.8 and 1.9).
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: the shared support module panics on a broken fixture"
)]

use slopvac_fs::fork_fence::FencedCommand as _;
use std::fs;

use assert_cmd::Command;
use predicates::prelude::*;
use rstest::rstest;

use crate::support;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const CAP: u64 = 64 * 1024 * 1024;
/// "leverage" has the substitution "use". The first finding on "We" has none.
const FIXABLE: &str = "# Title\n\nWe leverage the parser.\n";
/// `FIXABLE` after the one substitution, nothing else changed.
const FIXED: &str = "# Title\n\nWe use the parser.\n";

fn slopvac(dir: &std::path::Path) -> Result<Command, Box<dyn std::error::Error>> {
    let mut cmd = Command::cargo_bin("slopvac")?;
    cmd.current_dir(dir)
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1");
    for var in ["SLOPVAC_OFFLINE", "SLOPVAC_LOG", "FORCE_COLOR"] {
        cmd.env_remove(var);
    }
    Ok(cmd)
}

/// An empty project directory.
fn empty_project() -> std::io::Result<tempfile::TempDir> {
    tempfile::tempdir_in(support::neutral_dir())
}

/// Turns on the STE rule that substitutes "use" for "leverage". STE ships off.
const CONFIG: &str =
    "schema_version = 3\n\n[rules]\n\"ste-words.approved-word-substitution\" = \"warning\"\n";

/// A project directory holding `a.md` with `text`, and [`CONFIG`] as its `slopvac.toml`.
fn project(text: &str) -> std::io::Result<tempfile::TempDir> {
    let dir = empty_project()?;
    fs::write(dir.path().join("a.md"), text)?;
    fs::write(dir.path().join("slopvac.toml"), CONFIG)?;
    Ok(dir)
}

fn entries(dir: &std::path::Path) -> std::io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(dir)? {
        names.push(entry?.file_name().to_string_lossy().into_owned());
    }
    names.sort();
    Ok(names)
}

#[rstest]
#[case::nothing_to_fix(FIXED)]
#[case::finding_without_a_replacement("# Title\n\nWe wrote the parser in a week.\n")]
fn a_file_with_no_applicable_fix_is_not_written(#[case] text: &str) -> TestResult {
    let dir = project(text)?;
    let before = fs::metadata(dir.path().join("a.md"))?.modified()?;
    slopvac(dir.path())?
        .args(["lint", "--fix", "a.md"])
        .assert()
        .code(0);
    let after = fs::metadata(dir.path().join("a.md"))?.modified()?;
    assert_eq!(fs::read_to_string(dir.path().join("a.md"))?, text);
    assert_eq!(before, after, "the file was rewritten");
    Ok(())
}

/// Malformed front matter is not a parser failure: the body is still linted and fixed, as it
/// was before a contained parser failure made a file incomplete.
#[rstest]
#[case::toml("+++\ntitle = \n+++\n")]
#[case::yaml("---\ntitle: [unclosed\n---\n")]
#[case::json("{\"title\": }\n\n")]
fn a_file_with_malformed_front_matter_is_linted_and_fixed(#[case] front: &str) -> TestResult {
    let dir = project(&format!("{front}{FIXABLE}"))?;
    slopvac(dir.path())?
        .args(["lint", "--fix", "a.md"])
        .assert()
        .code(0);
    assert_eq!(
        fs::read_to_string(dir.path().join("a.md"))?,
        format!("{front}{FIXED}")
    );
    Ok(())
}

#[test]
fn a_file_over_the_size_cap_is_refused_and_left_alone() -> TestResult {
    let dir = empty_project()?;
    let file = dir.path().join("big.md");
    fs::File::create(&file)?.set_len(CAP + 1)?;
    slopvac(dir.path())?
        .args(["lint", "--fix", "big.md"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("document-too-large"));
    assert_eq!(fs::metadata(&file)?.len(), CAP + 1);
    Ok(())
}

#[test]
fn a_file_outside_the_working_directory_is_refused_and_left_alone() -> TestResult {
    let project_dir = empty_project()?;
    let outside = project(FIXABLE)?;
    let target = outside.path().join("a.md");
    slopvac(project_dir.path())?
        .args(["lint", "--fix"])
        .arg(&target)
        .assert()
        .code(2)
        .stderr(predicate::str::contains("fix-outside-root"))
        .stderr(predicate::str::contains(target.to_string_lossy().as_ref()).not());
    assert_eq!(fs::read_to_string(&target)?, FIXABLE);
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_symlink_to_a_file_outside_the_working_directory_is_refused_and_left_alone() -> TestResult {
    let project_dir = empty_project()?;
    let outside = project(FIXABLE)?;
    std::os::unix::fs::symlink(
        outside.path().join("a.md"),
        project_dir.path().join("link.md"),
    )?;
    slopvac(project_dir.path())?
        .args(["lint", "--fix", "link.md"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("fix-outside-root"));
    assert_eq!(fs::read_to_string(outside.path().join("a.md"))?, FIXABLE);
    Ok(())
}

#[test]
fn explain_config_never_writes() -> TestResult {
    let dir = project(FIXABLE)?;
    slopvac(dir.path())?
        .args(["lint", "--explain-config", "--fix", "a.md"])
        .assert()
        .code(0);
    assert_eq!(fs::read_to_string(dir.path().join("a.md"))?, FIXABLE);
    Ok(())
}

#[test]
fn the_report_goes_to_out_and_the_fix_is_still_written() -> TestResult {
    let dir = project(FIXABLE)?;
    slopvac(dir.path())?
        .args([
            "lint", "--fix", "--format", "json", "--out", "r.json", "a.md",
        ])
        .assert()
        .code(0);
    assert_eq!(fs::read_to_string(dir.path().join("a.md"))?, FIXED);
    let report = fs::read_to_string(dir.path().join("r.json"))?;
    assert!(!report.contains("slop-lexicon"), "{report}");
    Ok(())
}

/// An `--out` that names a lint input, by any path to the same file, stops the run before any
/// write: exit 2 with `out-names-input`, the input unchanged and no report written.
#[rstest]
#[case::fix_same_path(&["--fix"], "a.md", "a.md")]
#[case::plain_same_path(&[], "a.md", "a.md")]
#[case::fix_dot_slash(&["--fix"], "./a.md", "a.md")]
#[case::plain_hard_link(&[], "hard.md", "a.md")]
#[case::fix_symlink(&["--fix"], "soft.md", "a.md")]
#[case::fix_directory_input(&["--fix"], "a.md", ".")]
fn an_out_that_names_an_input_is_refused_and_nothing_is_written(
    #[case] flags: &[&str],
    #[case] out: &str,
    #[case] target: &str,
) -> TestResult {
    let dir = project(FIXABLE)?;
    let input = dir.path().join("a.md");
    // A second name for the input, made only where the case uses it: a hard link would
    // otherwise turn every `--fix` into a `fix-hardlinked` refusal.
    match out {
        "hard.md" => fs::hard_link(&input, dir.path().join(out))?,
        "soft.md" => std::os::unix::fs::symlink("a.md", dir.path().join(out))?,
        _ => {}
    }
    let absolute = dir.path().to_string_lossy().into_owned();
    slopvac(dir.path())?
        .arg("lint")
        .args(flags)
        .args(["--format", "json", "--out", out, target])
        .assert()
        .code(2)
        .stdout(predicate::str::contains("report:").not())
        .stderr(predicate::str::contains("error[out-names-input]"))
        .stderr(predicate::str::contains(absolute.as_str()).not());
    assert_eq!(fs::read_to_string(&input)?, FIXABLE);
    // The alias is unchanged too: a rename over it would leave `a.md` as it was.
    match out {
        "hard.md" => assert_eq!(fs::read_to_string(dir.path().join(out))?, FIXABLE),
        "soft.md" => {
            assert!(fs::symlink_metadata(dir.path().join(out))?.is_symlink());
            assert_eq!(
                fs::read_link(dir.path().join(out))?,
                std::path::Path::new("a.md")
            );
            assert_eq!(fs::read_to_string(dir.path().join(out))?, FIXABLE);
        }
        _ => {}
    }
    Ok(())
}

/// An `--out` beneath a regular file can never be written. The run refuses with
/// `output-failed` before linting, so `--fix` leaves the input as it was.
#[cfg(unix)]
#[test]
fn an_out_beneath_a_file_is_refused_before_fix_runs() -> TestResult {
    let dir = project(FIXABLE)?;
    fs::write(dir.path().join("plain"), "x")?;
    slopvac(dir.path())?
        .args(["lint", "--fix", "--out", "plain/x.json", "a.md"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("error[output-failed]"));
    assert_eq!(fs::read_to_string(dir.path().join("a.md"))?, FIXABLE);
    Ok(())
}

/// A glob operand with a component over the file name limit cannot be a literal file, so the
/// early identity check leaves it to discovery instead of refusing with `input-unreadable`.
#[cfg(unix)]
#[test]
fn a_long_glob_operand_is_not_refused_by_the_identity_check() -> TestResult {
    let dir = project(FIXABLE)?;
    fs::write(dir.path().join("out.json"), "")?;
    let glob = format!("{{a,{}}}.md", "x".repeat(300));
    slopvac(dir.path())?
        .args(["lint", "--out", "out.json", &glob])
        .assert()
        .stderr(predicate::str::contains("input-unreadable").not());
    // Discovery expanded the glob: the completed report names the matched file.
    assert!(fs::read_to_string(dir.path().join("out.json"))?.contains("a.md"));
    Ok(())
}

/// A glob character does not hide a permission error. A literal `{left,right}` directory that
/// cannot be searched shadows the expansion, because discovery prefers literal paths, so the
/// run refuses with `input-unreadable` and writes no report.
#[cfg(unix)]
#[test]
fn an_unsearchable_literal_glob_directory_is_refused() -> TestResult {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = project(FIXABLE)?;
    fs::create_dir(dir.path().join("left"))?;
    fs::write(dir.path().join("left/a.md"), FIXABLE)?;
    let literal = dir.path().join("{left,right}");
    fs::create_dir(&literal)?;
    fs::write(literal.join("a.md"), FIXABLE)?;
    fs::write(dir.path().join("out.json"), "")?;
    fs::set_permissions(&literal, fs::Permissions::from_mode(0o600))?;
    // A superuser searches the directory anyway, so the probe cannot fail.
    let probe_can_fail = fs::metadata(literal.join("a.md")).is_err();
    let result = slopvac(dir.path()).and_then(|mut cmd| {
        Ok(cmd
            .args(["lint", "--out", "out.json", "{left,right}/a.md"])
            .output()?)
    });
    fs::set_permissions(&literal, fs::Permissions::from_mode(0o700))?;
    if !probe_can_fail {
        return Ok(());
    }
    let output = result?;
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8(output.stderr)?;
    assert!(stderr.contains("error[input-unreadable]"), "{stderr}");
    assert_eq!(fs::read_to_string(dir.path().join("out.json"))?, "");
    Ok(())
}

/// A probe of the `--out` path that fails for a reason other than a missing file stops the run
/// with `output-failed`, instead of linting as if no input were named.
#[cfg(unix)]
#[test]
fn an_out_that_cannot_be_examined_is_refused() -> TestResult {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = project(FIXABLE)?;
    let locked = dir.path().join("locked");
    fs::create_dir(&locked)?;
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000))?;
    // A superuser reads the directory anyway, so the probe cannot fail.
    let probe_can_fail = fs::read_dir(&locked).is_err();
    let result = slopvac(dir.path()).and_then(|mut cmd| {
        Ok(cmd
            .args(["lint", "--fix", "--out", "locked/r.json", "a.md"])
            .output()?)
    });
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700))?;
    if !probe_can_fail {
        return Ok(());
    }
    let output = result?;
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8(output.stderr)?;
    assert!(
        stderr.contains("error[output-failed]") && !stderr.contains("input-unreadable"),
        "{stderr}"
    );
    assert!(!locked.join("r.json").exists());
    assert_eq!(fs::read_to_string(dir.path().join("a.md"))?, FIXABLE);
    Ok(())
}

#[test]
fn an_out_that_does_not_exist_yet_is_not_an_input() -> TestResult {
    let dir = project(FIXABLE)?;
    slopvac(dir.path())?
        .args(["lint", "--fix", "--out", "new.txt", "a.md"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("report: new.txt"));
    assert_eq!(fs::read_to_string(dir.path().join("a.md"))?, FIXED);
    Ok(())
}

/// A run that stops before discovery, or a file that discovery rejects, still never replaces an
/// input named on the command line: an invalid config, and a file the code-comments mode
/// rejects. An `--out` through a directory that does not exist is compared as delivery will
/// write it, and no directory is made.
#[rstest]
#[case::invalid_config(&["--fix", "--out", "a.md", "a.md"], true)]
#[case::normalised_operand(&["--fix", "--out", "a.md", "missing/../a.md"], true)]
#[case::rejected_file(&["--mode", "code-comments", "--out", "a.md", "a.md"], false)]
#[case::normalised_out(&["--fix", "--out", "missing/../a.md", "a.md"], false)]
#[case::normalised_out_directory(&["--fix", "--out", "missing/../a.md", "."], false)]
fn an_out_that_names_an_operand_is_refused_before_any_report(
    #[case] args: &[&str],
    #[case] invalid_config: bool,
) -> TestResult {
    let dir = project(FIXABLE)?;
    if invalid_config {
        fs::write(dir.path().join("slopvac.toml"), "not = [valid\n")?;
    }
    slopvac(dir.path())?
        .arg("lint")
        .args(args)
        .assert()
        .code(2)
        .stderr(predicate::str::contains("error[out-names-input]"));
    assert_eq!(fs::read(dir.path().join("a.md"))?, FIXABLE.as_bytes());
    assert!(!dir.path().join("missing").exists());
    Ok(())
}

/// Standard input redirected from the `--out` file is an input too. `assert_cmd` always pipes
/// standard input, so the file goes in through `std::process`.
#[test]
fn an_out_that_standard_input_reads_is_refused() -> TestResult {
    let dir = project(FIXABLE)?;
    let output = std::process::Command::new(assert_cmd::cargo::cargo_bin("slopvac"))
        .current_dir(dir.path())
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env_remove("SLOPVAC_OFFLINE")
        .env_remove("SLOPVAC_LOG")
        .env_remove("FORCE_COLOR")
        .args(["lint", "--stdin", "--out", "a.md"])
        .stdin(fs::File::open(dir.path().join("a.md"))?)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn_fenced()?
        .wait_with_output()?;
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8(output.stderr)?;
    assert!(stderr.contains("error[out-names-input]"), "{stderr}");
    assert_eq!(fs::read_to_string(dir.path().join("a.md"))?, FIXABLE);
    Ok(())
}

/// With `--format json` the refusal prints the incomplete report, with the refusal as its
/// notice, to stdout, and the `--out` file stays as it was: for a path that discovery
/// reaches and for one that the command line names.
#[rstest]
#[case::discovered(&["lint", "--fix", "--format", "json", "--out", "a.md", "."])]
#[case::named(&["lint", "--format", "json", "--out", "a.md", "a.md"])]
fn a_json_out_refusal_prints_the_refused_report_to_stdout(#[case] args: &[&str]) -> TestResult {
    let dir = project(FIXABLE)?;
    let output = slopvac(dir.path())?.args(args).output()?;
    assert_eq!(output.status.code(), Some(2));
    let report: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(report["notices"][0]["code"], "out-names-input", "{report}");
    assert_eq!(report["documents"], serde_json::json!([]), "{report}");
    assert_eq!(report["summary"]["passed"], false, "{report}");
    assert_eq!(fs::read_to_string(dir.path().join("a.md"))?, FIXABLE);
    Ok(())
}

/// `--fix` with `--stdin` is a `usage` error with empty stdout, also when standard input is
/// the `--out` file and when the config does not load: the option check comes before the
/// collision check and the refused report.
#[rstest]
#[case::valid_config(false)]
#[case::invalid_config(true)]
fn fix_with_stdin_is_a_usage_error_before_the_out_collision(
    #[case] invalid_config: bool,
) -> TestResult {
    let dir = project(FIXABLE)?;
    if invalid_config {
        fs::write(dir.path().join("slopvac.toml"), "not = [valid\n")?;
    }
    let output = std::process::Command::new(assert_cmd::cargo::cargo_bin("slopvac"))
        .current_dir(dir.path())
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env_remove("SLOPVAC_OFFLINE")
        .env_remove("SLOPVAC_LOG")
        .env_remove("FORCE_COLOR")
        .args([
            "lint", "--fix", "--stdin", "--format", "json", "--out", "a.md",
        ])
        .stdin(fs::File::open(dir.path().join("a.md"))?)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn_fenced()?
        .wait_with_output()?;
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty(), "{:?}", output.stdout);
    let stderr = String::from_utf8(output.stderr)?;
    assert!(stderr.contains("error[usage]"), "{stderr}");
    assert_eq!(fs::read_to_string(dir.path().join("a.md"))?, FIXABLE);
    Ok(())
}

#[test]
fn standard_input_is_refused_as_a_usage_error_and_nothing_is_written() -> TestResult {
    let dir = empty_project()?;
    slopvac(dir.path())?
        .args(["lint", "--fix", "--stdin", "--language", "markdown"])
        .write_stdin(FIXABLE)
        .assert()
        .code(2)
        .stdout("")
        .stderr(predicate::str::contains("error[usage]"));
    assert!(entries(dir.path())?.is_empty(), "stdin produced a file");
    Ok(())
}

/// A document that trips the context-tag ceiling: 150000 eight-byte sentences in one
/// paragraph, over the one tag for every 64 bytes the ceiling allows.
fn over_budget() -> String {
    format!("{}\n", vec!["It must."; 150_000].join(" "))
}

#[rstest]
#[case::lint(&["lint"])]
#[case::lint_fix(&["lint", "--fix"])]
fn nightly_an_over_budget_document_reports_the_same_code_with_and_without_fix(
    #[case] args: &[&str],
) -> TestResult {
    let dir = project(&over_budget())?;
    slopvac(dir.path())?
        .args(args)
        .arg("a.md")
        .assert()
        .code(2)
        .stderr(predicate::str::contains("error[context-budget-exceeded]"));
    Ok(())
}

/// 300000 sentences of 3 bytes in one paragraph.
fn too_many_sentences() -> (String, &'static str, usize) {
    let text = format!("{}\n", vec!["Go."; 300_000].join(" "));
    let limit = text.len() / 8 + 65_536;
    (text, "sentences", limit)
}

/// 300000 table cells of one character.
fn too_many_cells() -> (String, &'static str, usize) {
    let row = format!("{}|\n", "|a".repeat(100));
    let rule = format!("{}|\n", "|-".repeat(100));
    let text = format!("{row}{rule}{}", row.repeat(3_000));
    let limit = text.len() / 4 + 65_536;
    (text, "table-cells", limit)
}

/// The same document as `over_budget`, with its expected budget name and limit.
fn too_many_tags() -> (String, &'static str, usize) {
    let text = over_budget();
    let limit = text.len() / 64 + 65_536;
    (text, "tags", limit)
}

/// The data of a refused budget is exactly `budget`, `limit` and `path`, with the path shown
/// relative to the project root, and the report validates against the published schema.
#[test]
fn nightly_a_refused_budget_notice_carries_exactly_budget_limit_and_the_relative_path() -> TestResult
{
    let dir = empty_project()?;
    fs::create_dir(dir.path().join("docs"))?;
    // 150000 sentences of 8 bytes joined by one space, and a newline: 1_350_000 bytes. The
    // tag ceiling is one tag for every 64 bytes, plus 65_536: 21_093 + 65_536.
    fs::write(dir.path().join("docs/a.md"), over_budget())?;
    slopvac(dir.path())?
        .args(["lint", "--format", "json", "--out", "r.json", "docs/a.md"])
        .assert()
        .code(2);
    let report: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(dir.path().join("r.json"))?)?;
    assert_eq!(
        report["notices"][0]["data"],
        serde_json::json!({"budget": "tags", "limit": 86_629, "path": "docs/a.md"}),
        "{report}"
    );
    let errors: Vec<String> = support::report_validator()
        .iter_errors(&report)
        .map(|e| format!("{e} at {}", e.instance_path()))
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
    Ok(())
}

#[rstest]
#[case::tags(too_many_tags())]
#[case::sentences(too_many_sentences())]
#[case::table_cells(too_many_cells())]
fn nightly_each_refused_budget_is_named_in_the_notice_data(
    #[case] input: (String, &'static str, usize),
) -> TestResult {
    let (text, budget, limit) = input;
    let dir = project(&text)?;
    slopvac(dir.path())?
        .args(["lint", "--format", "json", "--out", "r.json", "a.md"])
        .assert()
        .code(2);
    let report: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(dir.path().join("r.json"))?)?;
    let notice = &report["notices"][0];
    assert_eq!(notice["code"], "context-budget-exceeded", "{report}");
    assert_eq!(notice["data"]["budget"], budget, "{report}");
    assert_eq!(notice["data"]["limit"], limit, "{report}");
    assert_eq!(notice["data"]["path"], "a.md", "{report}");
    let message = notice["message"].as_str().unwrap_or_default();
    assert!(
        !message.contains("Go.") && !message.contains("must"),
        "{message}"
    );
    Ok(())
}

mod compat {
    mod preserve {
        use super::super::*;

        /// Compat: opt:lint:--fix
        #[test]
        fn a_fixable_finding_is_written_and_the_report_describes_the_fixed_file() -> TestResult {
            let dir = project(FIXABLE)?;
            slopvac(dir.path())?
                .args(["lint", "--fix", "a.md"])
                .assert()
                // The error finding on "leverage" is gone with the word, so the gate now passes.
                .code(0)
                .stdout(predicate::str::contains("first-person-plural"))
                .stdout(predicate::str::contains("approved-word-substitution").not())
                .stdout(predicate::str::contains("slop-lexicon").not());
            assert_eq!(fs::read_to_string(dir.path().join("a.md"))?, FIXED);
            assert_eq!(
                entries(dir.path())?,
                ["a.md", "slopvac.toml"],
                "no temporary file is left"
            );
            Ok(())
        }

        /// Compat: behavior:fix-safe-substitutions
        #[test]
        fn a_gate_that_still_fails_after_the_fix_exits_1() -> TestResult {
            // "robust" is a slop word with no substitution, so it stays and keeps the gate failed.
            let dir = project("# Title\n\nWe leverage a robust parser.\n")?;
            slopvac(dir.path())?
                .args(["lint", "--fix", "a.md"])
                .assert()
                .code(1)
                .stdout(predicate::str::contains("robust"));
            assert_eq!(
                fs::read_to_string(dir.path().join("a.md"))?,
                "# Title\n\nWe use a robust parser.\n"
            );
            Ok(())
        }
    }
}
