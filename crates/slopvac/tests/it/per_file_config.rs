//! Each file takes its config from its own directory, never from the working directory
//! (config.md, section 2, rules 3 and 4). Every case runs from two working directories and
//! expects the same report from both.
#![cfg(unix)]

use std::fs;
use std::path::Path;

use rstest::rstest;
use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

/// Two findings under the core defaults: `orwell.unsupported-evaluative` and
/// `prose-inflation.slop-lexicon`. It also miscases the terms `HPE Synergy` and `Acme`.
const DOC: &str = "# Title\n\nIt is robust. We run hpe synergy from ACME here.\n";
const BROKEN: &str = "schema_version = 3\nbogus = 1\n";
const CASING: &str = "core:terms.casing";
const SLOP: &str = "core:prose-inflation.slop-lexicon";
const EVALUATIVE: &str = "core:orwell.unsupported-evaluative";

#[expect(clippy::unwrap_used, reason = "test helper: a panic is a failed test")]
fn write(root: &Path, name: &str, text: &str) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn terms(term: &str) -> String {
    format!("schema_version = 3\n[[terms]]\nterm = \"{term}\"\n")
}

struct Run {
    code: Option<i32>,
    report: Value,
    stderr: String,
}

/// `slopvac lint --format json <operand>` from `cwd`, with `home` as `HOME`.
#[expect(clippy::unwrap_used, reason = "test helper: a panic is a failed test")]
fn lint(cwd: &Path, home: &Path, operand: &str) -> Run {
    let out = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("HOME", home)
        .current_dir(cwd)
        .args(["lint", "--format", "json", operand])
        .output()
        .unwrap();
    let report = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    assert_ne!(report, Value::Null, "a JSON report: {out:?}");
    Run {
        code: out.status.code(),
        report,
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

/// The run of `operand` from `first` and from `second`, which must give the same report. The
/// two processes run side by side, which keeps a case under a second.
#[expect(clippy::expect_used, reason = "test helper: a panic is a failed test")]
fn from_both(first: &Path, second: &Path, home: &Path, operand: &str) -> Run {
    let (one, two) = std::thread::scope(|scope| {
        let a = scope.spawn(|| lint(first, home, operand));
        let b = scope.spawn(|| lint(second, home, operand));
        (a.join(), b.join())
    });
    let (one, two) = (one.expect("first run"), two.expect("second run"));
    assert_eq!(
        one.report, two.report,
        "the working directory changed the report"
    );
    assert_eq!(one.code, two.code);
    one
}

#[expect(clippy::unwrap_used, reason = "test helper: a panic is a failed test")]
fn rules(report: &Value) -> Vec<&str> {
    report["documents"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|d| d["findings"].as_array().unwrap())
        .map(|f| f["rule_id"].as_str().unwrap())
        .collect()
}

#[expect(clippy::unwrap_used, reason = "test helper: a panic is a failed test")]
fn notice_codes(report: &Value) -> Vec<&str> {
    report["notices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["code"].as_str().unwrap())
        .collect()
}

#[expect(clippy::unwrap_used, reason = "test helper: a panic is a failed test")]
fn notice_paths(report: &Value) -> Vec<&str> {
    report["notices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["path"].as_str().unwrap())
        .collect()
}

/// A configless file takes the core defaults: neither working directory's
/// `.slopvac/terms.toml` applies to it.
/// PR-justified: the working directory is process state, so each case needs real subprocesses.
#[test]
fn a_configless_file_reads_no_terms_file_from_either_working_directory() {
    let guard = tempfile::tempdir().unwrap();
    let t = guard.path();
    write(t, "a/.slopvac/terms.toml", &terms("HPE Synergy"));
    write(t, "b/.slopvac/terms.toml", &terms("Acme"));
    write(t, "doc/x.md", DOC);
    fs::create_dir(t.join("doc/.git")).unwrap();
    let run = from_both(&t.join("a"), &t.join("b"), &t.join("home"), "../doc/x.md");
    assert_eq!(run.code, Some(1), "{}", run.report);
    assert!(!rules(&run.report).contains(&CASING), "{}", run.report);
}

/// Standard input without `--stdin-filename` walks from the working directory. When that walk
/// finds no config, the input takes the core defaults, and the working directory's
/// `.slopvac/terms.toml` does not apply to it.
/// PR-justified: the working directory is process state, so each case needs real subprocesses.
#[test]
fn configless_standard_input_reads_no_terms_file_from_the_working_directory() {
    let guard = tempfile::tempdir().unwrap();
    let t = guard.path();
    write(t, "a/.slopvac/terms.toml", &terms("HPE Synergy"));
    write(t, "b/.slopvac/terms.toml", &terms("Acme"));
    fs::create_dir(t.join("a/.git")).unwrap();
    fs::create_dir(t.join("b/.git")).unwrap();
    std::thread::scope(|scope| {
        for dir in ["a", "b"] {
            scope.spawn(move || {
                let out = Command::new(cargo_bin!("slopvac"))
                    .env("NO_COLOR", "1")
                    .env("SLOPVAC_NO_UPDATE_CHECK", "1")
                    .env("HOME", t.join("home"))
                    .current_dir(t.join(dir))
                    .args(["lint", "--format", "json", "--stdin"])
                    .stdin(DOC)
                    .output()
                    .unwrap();
                let report: Value = serde_json::from_slice(&out.stdout).unwrap();
                assert_eq!(out.status.code(), Some(1), "{dir}: {report}");
                assert!(rules(&report).contains(&SLOP), "{dir}: {report}");
                assert!(!rules(&report).contains(&CASING), "{dir}: {report}");
            });
        }
    });
}

/// A file outside a repository, linted from inside it, gets neither the repository's settings
/// nor its terms file.
/// PR-justified: the working directory is process state, so each case needs real subprocesses.
#[test]
fn an_outside_repo_file_linted_from_inside_a_repo_gets_no_repo_settings_or_terms() {
    let guard = tempfile::tempdir().unwrap();
    let t = guard.path();
    write(
        t,
        "repo/slopvac.toml",
        "schema_version = 3\n[rules]\n\"prose-inflation.slop-lexicon\" = \"off\"\n",
    );
    write(t, "repo/.slopvac/terms.toml", &terms("HPE Synergy"));
    fs::create_dir(t.join("repo/.git")).unwrap();
    write(t, "out/x.md", DOC);
    fs::create_dir(t.join("out/.git")).unwrap();
    fs::create_dir(t.join("side")).unwrap();
    let run = from_both(
        &t.join("repo"),
        &t.join("side"),
        &t.join("home"),
        "../out/x.md",
    );
    let found = rules(&run.report);
    assert!(found.contains(&SLOP), "{}", run.report);
    assert!(!found.contains(&CASING), "{}", run.report);
}

/// A config above the home directory does not apply below it.
/// PR-justified: `HOME` and the working directory are process state; one run per directory.
#[test]
fn a_config_above_home_does_not_apply_below_it() {
    let guard = tempfile::tempdir().unwrap();
    let t = guard.path();
    write(
        t,
        "slopvac.toml",
        "schema_version = 3\n[rules]\n\"prose-inflation.slop-lexicon\" = \"off\"\n",
    );
    write(t, "home/proj/x.md", DOC);
    fs::create_dir_all(t.join("home/c1")).unwrap();
    fs::create_dir_all(t.join("home/c2")).unwrap();
    let home = t.join("home");
    let run = from_both(&home.join("c1"), &home.join("c2"), &home, "../proj/x.md");
    assert!(rules(&run.report).contains(&SLOP), "{}", run.report);
}

/// A broken config at a ceiling (the root of a repository, or the home directory) is reported,
/// even when a config above that ceiling excludes the file: the check of the enclosing
/// `exclude` stops at the ceiling as the walk does.
/// PR-justified: `HOME` and the working directory are process state; one run per directory.
#[rstest]
#[case::repository(".git")]
#[case::home("")]
fn a_broken_config_at_a_ceiling_is_reported_despite_an_excluding_config_above_it(
    #[case] marker: &str,
) {
    let guard = tempfile::tempdir().unwrap();
    let t = guard.path();
    write(
        t,
        "p/slopvac.toml",
        "schema_version = 3\nexclude = [\"r/**\"]\n",
    );
    write(t, "p/r/slopvac.toml", BROKEN);
    write(t, "p/r/x.md", DOC);
    let home = if marker.is_empty() {
        t.join("p/r")
    } else {
        fs::create_dir(t.join("p/r").join(marker)).unwrap();
        t.join("home")
    };
    fs::create_dir(t.join("c1")).unwrap();
    fs::create_dir(t.join("c2")).unwrap();
    let run = from_both(&t.join("c1"), &t.join("c2"), &home, "../p/r/x.md");
    assert_eq!(run.code, Some(2), "{}", run.report);
    assert_eq!(
        notice_codes(&run.report),
        ["config-unknown-key"],
        "{}",
        run.report
    );
    // The notice names the config that failed, not the enclosing one that excludes the file.
    assert_eq!(
        notice_paths(&run.report),
        ["<external>/slopvac.toml"],
        "{}",
        run.report
    );
}

/// Below the ceiling, the enclosing config's `exclude` still drops a file whose own config
/// fails to load: a compatibility assertion, as at main.
#[test]
fn a_broken_config_below_the_ceiling_stays_hidden_by_an_excluding_config_above_it() {
    let guard = tempfile::tempdir().unwrap();
    let t = guard.path();
    write(
        t,
        "p/slopvac.toml",
        "schema_version = 3\nexclude = [\"r/**\"]\n",
    );
    fs::create_dir(t.join("p/.git")).unwrap();
    write(t, "p/r/slopvac.toml", BROKEN);
    write(t, "p/r/x.md", DOC);
    fs::create_dir(t.join("c1")).unwrap();
    fs::create_dir(t.join("c2")).unwrap();
    let run = from_both(&t.join("c1"), &t.join("c2"), &t.join("home"), "../p/r/x.md");
    assert!(
        !notice_codes(&run.report).contains(&"config-unknown-key"),
        "{}",
        run.report
    );
    assert_ne!(run.code, Some(2), "{}", run.report);
}

/// Run `slopvac <args>` from `cwd` with `home` as `HOME`.
#[expect(clippy::unwrap_used, reason = "test helper: a panic is a failed test")]
fn slopvac(cwd: &Path, home: &Path, args: &[&str]) -> std::process::Output {
    Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("HOME", home)
        .current_dir(cwd)
        .args(args)
        .output()
        .unwrap()
}

/// `explain` and `rules` with no config have no config directory, so no terms path is joined
/// onto an empty root: a malformed `.slopvac/terms.toml` in the working directory is never
/// read, and both working directories give the same output.
/// PR-justified: the stray file sits in the process working directory, which only a real
/// subprocess can change; two runs per case, one case per command.
#[rstest]
#[case::explain(&["explain", "core:prose-inflation.slop-lexicon"])]
#[case::rules(&["rules"])]
fn a_configless_inspection_reads_no_terms_file_from_the_working_directory(#[case] args: &[&str]) {
    let guard = tempfile::tempdir().unwrap();
    let t = guard.path();
    write(t, "a/.slopvac/terms.toml", "garbage = [\n");
    fs::create_dir(t.join("a/.git")).unwrap();
    fs::create_dir_all(t.join("b/.git")).unwrap();
    let home = t.join("home");
    let (stray, clean) = std::thread::scope(|scope| {
        let a = scope.spawn(|| slopvac(&t.join("a"), &home, args));
        let b = scope.spawn(|| slopvac(&t.join("b"), &home, args));
        (a.join().expect("stray run"), b.join().expect("clean run"))
    });
    assert!(
        clean.status.success(),
        "{}",
        String::from_utf8_lossy(&clean.stderr)
    );
    assert!(
        stray.status.success(),
        "{}",
        String::from_utf8_lossy(&stray.stderr)
    );
    assert_eq!(stray.stdout, clean.stdout);
}

/// A relative `HOME` is no home ceiling, in every working directory: it would resolve against
/// the process working directory, so the same operand could stop below an outer config from one
/// directory and apply it from another (config.md, section 2).
/// PR-justified: `HOME` and the working directory are process state; one run per directory.
#[test]
fn a_relative_home_is_no_ceiling_from_any_working_directory() {
    let guard = tempfile::tempdir().unwrap();
    let t = guard.path();
    write(
        t,
        "slopvac.toml",
        "schema_version = 3\n[rules]\n\"prose-inflation.slop-lexicon\" = \"off\"\n",
    );
    write(t, "home/proj/x.md", DOC);
    fs::create_dir(t.join("c2")).unwrap();
    let operand = t.join("home/proj/x.md");
    let operand = operand.to_str().unwrap();
    // `home` exists below the first directory only.
    let (one, two) = std::thread::scope(|scope| {
        let a = scope.spawn(|| lint(t, Path::new("home"), operand));
        let b = scope.spawn(|| lint(&t.join("c2"), Path::new("home"), operand));
        (a.join().expect("first run"), b.join().expect("second run"))
    });
    for run in [&one, &two] {
        // The document was linted: one document, with the finding no config suppresses, and
        // the suppressed one absent.
        assert_eq!(run.report["documents"].as_array().map(Vec::len), Some(1));
        assert_eq!(run.code, Some(1), "{}", run.report);
        assert!(rules(&run.report).contains(&EVALUATIVE), "{}", run.report);
        assert!(!rules(&run.report).contains(&SLOP), "{}", run.report);
    }
    assert_eq!(rules(&one.report), rules(&two.report), "{}", one.report);
}

/// `slopvac lint --format json --stdin <args>` from `cwd`, with `input` on standard input. A
/// run that delivers no report has `Value::Null` as its report.
#[expect(clippy::unwrap_used, reason = "test helper: a panic is a failed test")]
fn lint_stdin(cwd: &Path, home: &Path, args: &[&str], input: &str) -> Run {
    let out = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("HOME", home)
        .current_dir(cwd)
        .args(["lint", "--format", "json", "--stdin"])
        .args(args)
        .stdin(input)
        .output()
        .unwrap();
    Run {
        code: out.status.code(),
        report: serde_json::from_slice(&out.stdout).unwrap_or(Value::Null),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

/// [`lint_stdin`] from `first` and from `second`, side by side, which must give the same report.
#[expect(clippy::expect_used, reason = "test helper: a panic is a failed test")]
fn stdin_from_both(dirs: (&Path, &Path), home: &Path, args: &[&str], input: &str) -> Run {
    let (one, two) = std::thread::scope(|scope| {
        let a = scope.spawn(|| lint_stdin(dirs.0, home, args, input));
        let b = scope.spawn(|| lint_stdin(dirs.1, home, args, input));
        (a.join().expect("first run"), b.join().expect("second run"))
    });
    assert_eq!(
        one.report, two.report,
        "the working directory changed the report"
    );
    assert_eq!(one.code, two.code);
    one
}

#[expect(clippy::unwrap_used, reason = "test helper: a panic is a failed test")]
fn document_paths(report: &Value) -> Vec<&str> {
    report["documents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["path"].as_str().unwrap())
        .collect()
}

/// Standard input with `--stdin-filename` takes the nearest config of that path, a nested one
/// included, from any working directory: neither a config that does not load nor one with
/// other terms in the working directory applies. The path need not exist, and the report
/// names the document `<stdin>`.
/// PR-justified: the working directory is process state; one run per directory.
#[test]
fn standard_input_takes_the_nested_config_of_its_stdin_filename() {
    let guard = tempfile::tempdir().unwrap();
    let t = guard.path();
    write(t, "a/slopvac.toml", BROKEN);
    write(t, "b/slopvac.toml", "schema_version = 3\n");
    write(t, "b/.slopvac/terms.toml", &terms("Acme"));
    write(t, "proj/slopvac.toml", "schema_version = 3\n");
    write(t, "proj/sub/slopvac.toml", "schema_version = 3\n");
    write(t, "proj/sub/.slopvac/terms.toml", &terms("HPE Synergy"));
    for dir in ["a", "b", "proj"] {
        fs::create_dir(t.join(dir).join(".git")).unwrap();
    }
    let args = ["--stdin-filename", "../proj/sub/unsaved/x.md"];
    let run = stdin_from_both((&t.join("a"), &t.join("b")), &t.join("home"), &args, DOC);
    assert_eq!(run.code, Some(1), "{}", run.report);
    assert_eq!(document_paths(&run.report), ["<stdin>"], "{}", run.report);
    let found = rules(&run.report);
    assert_eq!(
        found.iter().filter(|r| **r == CASING).count(),
        1,
        "{}",
        run.report
    );
    assert!(notice_codes(&run.report).is_empty(), "{}", run.report);
}

/// The `mode` of the `--stdin-filename` config, not of the working directory's, decides the
/// languages that standard input accepts: `python` fits its `code-comments` mode, and a run
/// without `--language` is refused before any report.
/// PR-justified: the working directory is process state; two runs.
#[test]
fn standard_input_takes_the_mode_of_its_stdin_filename_config() {
    let guard = tempfile::tempdir().unwrap();
    let t = guard.path();
    write(
        t,
        "cwd/slopvac.toml",
        "schema_version = 3\nmode = \"prose\"\n",
    );
    write(
        t,
        "proj/slopvac.toml",
        "schema_version = 3\nmode = \"code-comments\"\n",
    );
    for dir in ["cwd", "proj"] {
        fs::create_dir(t.join(dir).join(".git")).unwrap();
    }
    let (cwd, home) = (t.join("cwd"), t.join("home"));
    let source = "# It is robust.\nx = 1\n";
    let (with, without) = std::thread::scope(|scope| {
        let with = scope.spawn(|| {
            let args = ["--stdin-filename", "../proj/x.py", "--language", "python"];
            lint_stdin(&cwd, &home, &args, source)
        });
        let without =
            scope.spawn(|| lint_stdin(&cwd, &home, &["--stdin-filename", "../proj/x.py"], source));
        (with.join().unwrap(), without.join().unwrap())
    });
    assert_eq!(with.code, Some(1), "{}", with.report);
    assert!(rules(&with.report).contains(&EVALUATIVE), "{}", with.report);
    assert_eq!(without.code, Some(2), "{}", without.stderr);
    assert_eq!(without.report, Value::Null);
    assert!(
        without.stderr.contains(
            "--language is required with --stdin in code-comments mode, set by the mode key of "
        ),
        "{}",
        without.stderr
    );
}

/// A `--stdin-filename` path under no config takes the core defaults, whatever the working
/// directory's config and terms file say.
/// PR-justified: the working directory is process state; one run per directory.
#[test]
fn a_configless_stdin_filename_takes_the_core_defaults() {
    let guard = tempfile::tempdir().unwrap();
    let t = guard.path();
    write(t, "a/slopvac.toml", BROKEN);
    write(
        t,
        "b/slopvac.toml",
        "schema_version = 3\n[rules]\n\"prose-inflation.slop-lexicon\" = \"off\"\n",
    );
    write(t, "b/.slopvac/terms.toml", &terms("HPE Synergy"));
    for dir in ["a", "b", "doc"] {
        fs::create_dir_all(t.join(dir).join(".git")).unwrap();
    }
    let args = ["--stdin-filename", "../doc/x.md"];
    let run = stdin_from_both((&t.join("a"), &t.join("b")), &t.join("home"), &args, DOC);
    assert_eq!(run.code, Some(1), "{}", run.report);
    let found = rules(&run.report);
    assert!(found.contains(&SLOP), "{}", run.report);
    assert!(!found.contains(&CASING), "{}", run.report);
}

/// `--out` cannot name the `--stdin-filename` path, which the run promises not to write: an
/// existing file keeps its bytes, and a path that does not exist is not created. The refusal is
/// `out-names-input`, before any report.
#[test]
fn out_cannot_name_the_stdin_filename() {
    let guard = tempfile::tempdir().unwrap();
    let t = guard.path();
    write(t, "p/slopvac.toml", "schema_version = 3\n");
    write(t, "p/a.md", "kept\n");
    fs::create_dir(t.join("p/.git")).unwrap();
    let (cwd, home) = (t.join("p"), t.join("home"));
    for (identity, out) in [("a.md", "./a.md"), ("new/b.md", "new/../new/b.md")] {
        let args = ["--stdin-filename", identity, "--out", out];
        let run = lint_stdin(&cwd, &home, &args, DOC);
        assert_eq!(run.code, Some(2), "{identity}: {}", run.stderr);
        assert!(
            run.stderr.contains("error[out-names-input]"),
            "{identity}: {}",
            run.stderr
        );
    }
    assert_eq!(fs::read_to_string(cwd.join("a.md")).unwrap(), "kept\n");
    assert!(!cwd.join("new").exists());
}

/// A `--stdin-filename` whose existing part goes through a file, not a directory, is a usage
/// error: the walk does not skip the part that cannot be resolved and take the config above it.
#[test]
fn a_stdin_filename_through_a_file_is_a_usage_error() {
    let guard = tempfile::tempdir().unwrap();
    let t = guard.path();
    write(t, "p/slopvac.toml", "schema_version = 3\n");
    write(t, "p/a.md", "text\n");
    fs::create_dir(t.join("p/.git")).unwrap();
    let args = ["--stdin-filename", "a.md/x.md"];
    let run = lint_stdin(&t.join("p"), &t.join("home"), &args, DOC);
    assert_eq!(run.code, Some(2), "{}", run.stderr);
    assert_eq!(run.report, Value::Null);
    assert!(
        run.stderr.starts_with("error[usage]: --stdin-filename ")
            && run.stderr.contains(" cannot be resolved: not a directory."),
        "{}",
        run.stderr
    );
}
