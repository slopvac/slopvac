//! The `patterns` of a project terms file through `slopvac lint`: a match exempts a lexical
//! finding inside it and not one beside it; a pattern the engine refuses, a 65th pattern and
//! patterns past the byte budget each stop the run with exit 2; a slow pattern warns once per
//! run; and a document whose patterns spend its work budget is not checked.
//!
//! Each case runs the CLI and loads the rule catalog: in the CI nextest profile on a 64-core host,
//! alongside the rest of the suite, each took between 1 s and 2.5 s. The cases stay
//! in pull requests because the exit code and the JSON code of a terms refusal are routed only
//! at the binary boundary, which the engine tests do not reach.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::fs;
use std::path::Path;

use rstest::rstest;
use serde::Deserialize;
use snapbox::cmd::{Command, cargo_bin};

const RULE: &str = "core:docs-discipline.history-internal-reference";

/// Two tracker keys that `history-internal-reference` reports, at line 3.
const DOC: &str = "# Notes\n\nThe cache key follows ACME-1042 and PLAT-2001 for each tenant.\n";

/// The parts of a `lint --format json` report these tests read. Unknown members are ignored,
/// and a missing one fails the parse.
#[derive(Debug, Deserialize)]
struct Report {
    summary: Summary,
    documents: Vec<Doc>,
    notices: Vec<Notice>,
}

#[derive(Debug, Deserialize)]
struct Summary {
    documents: u64,
    passed: bool,
}

#[derive(Debug, Deserialize)]
struct Doc {
    findings: Vec<Finding>,
}

#[derive(Debug, Deserialize)]
struct Finding {
    rule_id: String,
    matched_text: String,
}

#[derive(Debug, Deserialize)]
struct Notice {
    code: String,
    level: String,
    message: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    data: Option<serde_json::Value>,
}

impl Report {
    /// The matched text of each finding of `rule`, in report order.
    fn matches_of(&self, rule: &str) -> Vec<&str> {
        self.documents
            .iter()
            .flat_map(|d| &d.findings)
            .filter(|f| f.rule_id == rule)
            .map(|f| f.matched_text.as_str())
            .collect()
    }

    fn codes(&self) -> Vec<&str> {
        self.notices.iter().map(|n| n.code.as_str()).collect()
    }
}

/// A project with a terms file of `patterns` entries and [`DOC`].
fn project(patterns: &[String]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("slopvac.toml"), "schema_version = 3\n").expect("config");
    let terms: String = std::iter::once("schema_version = 3\nterms = []\n".to_owned())
        .chain(
            patterns
                .iter()
                .map(|p| format!("\n[[patterns]]\npattern = '{p}'\n")),
        )
        .collect();
    fs::create_dir_all(dir.path().join(".slopvac")).expect("mkdir");
    fs::write(dir.path().join(".slopvac/terms.toml"), terms).expect("terms");
    fs::write(dir.path().join("doc.md"), DOC).expect("doc");
    dir
}

fn owned(patterns: &[&str]) -> Vec<String> {
    patterns.iter().map(|p| (*p).to_owned()).collect()
}

/// Run `slopvac lint --format json doc.md` in `dir`, require exit `code`, and parse its report.
/// A run that exits otherwise, or whose output is not a report, fails the test.
fn lint(dir: &Path, code: i32) -> Report {
    lint_docs(dir, &["doc.md"], code)
}

/// Run `slopvac lint --format json` on `docs` in `dir`, require exit `code`, and parse its
/// report.
fn lint_docs(dir: &Path, docs: &[&str], code: i32) -> Report {
    let out = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env_remove("SLOPVAC_LOG")
        .current_dir(dir)
        .args(["lint", "--format", "json"])
        .args(docs)
        .assert()
        .code(code)
        .get_output()
        .stdout
        .clone();
    report(&out)
}

/// The report in `stdout`; output that is not a lint report fails the test.
fn report(stdout: &[u8]) -> Report {
    serde_json::from_slice(stdout).expect("the output is a lint report")
}

/// A lint of `dir` that completed: exit 0, one document linted, no notice.
fn completed(dir: &Path) -> Report {
    let report = lint(dir, 0);
    assert_eq!(report.summary.documents, 1, "{report:?}");
    assert!(report.summary.passed, "{report:?}");
    assert_eq!(report.codes(), Vec::<&str>::new(), "{report:?}");
    report
}

#[test]
fn a_pattern_exempts_the_identifier_it_matches_and_not_its_neighbour() {
    let plain = completed(project(&[]).path());
    assert_eq!(plain.matches_of(RULE), ["ACME-1042", "PLAT-2001"]);
    let exempt = completed(project(&owned(&[r"\bACME-\d+\b"])).path());
    assert_eq!(exempt.matches_of(RULE), ["PLAT-2001"]);
}

#[rstest]
#[case::invalid("ACME-(")]
#[case::empty_match(r"(?:ACME-\d+)?")]
fn a_pattern_the_engine_refuses_stops_the_run(#[case] pattern: &str) {
    let report = lint(project(&owned(&[pattern])).path(), 2);
    assert_eq!(report.codes(), ["terms-invalid"], "{report:?}");
    assert_eq!(report.matches_of(RULE), Vec::<&str>::new(), "{report:?}");
}

#[test]
fn a_sixty_fifth_pattern_stops_the_run() {
    let patterns: Vec<String> = (0..65).map(|i| format!(r"\bACME{i}-\d+\b")).collect();
    let report = lint(project(&patterns).path(), 2);
    assert_eq!(report.codes(), ["terms-invalid"], "{report:?}");
    assert_eq!(report.matches_of(RULE), Vec::<&str>::new(), "{report:?}");
}

/// A terms file `file` of 64 patterns that match nothing and each repeat a two-item group
/// `repeat` times. With the callout before each item, 800 compiles to about 47 KiB and 1108 to
/// about 65,600 bytes. Four files of 1108, the 256 patterns of the cap, pass the 16 MiB budget
/// of compiled patterns at the last pattern.
fn heavy_terms(file: &str, repeat: usize) -> String {
    std::iter::once("schema_version = 3\nterms = []\n".to_owned())
        .chain(
            (0..64).map(|i| {
                format!("\n[[patterns]]\npattern = 'ACME{file}X{i}(?:x[a-z]){{{repeat}}}'\n")
            }),
        )
        .collect()
}

/// The byte budget holds for the run, and a group past it stops the run there. Settings
/// groups run in the order of their keys: here the group of `a.md`, whose terms file is
/// `a-terms.toml`, runs before the group of `b.md`, whose four heavy files pass the budget.
/// `--fix` has already written `a.md` when the second group refuses its patterns, and the run
/// exits 2 with `engine-unavailable`.
#[test]
fn the_byte_budget_holds_for_each_settings_group_and_an_earlier_group_keeps_its_fix() {
    let dir = tempfile::tempdir().expect("tempdir");
    let heavy: Vec<String> = (0..4).map(|f| format!("\"heavy-{f}.toml\"")).collect();
    fs::write(
        dir.path().join("slopvac.toml"),
        format!(
            "schema_version = 3\n\n[terms]\nfiles = [\"a-terms.toml\"]\n\n[[overrides]]\nfiles = [\"b.md\"]\n\n[overrides.terms]\nfiles = [{}]\n",
            heavy.join(", ")
        ),
    )
    .expect("config");
    fs::write(
        dir.path().join("a-terms.toml"),
        "schema_version = 3\nterms = []\n",
    )
    .expect("terms");
    for f in 0..4 {
        let terms = heavy_terms(&f.to_string(), 1108);
        fs::write(dir.path().join(format!("heavy-{f}.toml")), terms).expect("terms");
    }
    let fixable = "We will utilize the tool in order to leverage it.\n";
    for doc in ["a.md", "b.md"] {
        fs::write(dir.path().join(doc), fixable).expect("doc");
    }
    let out = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env_remove("SLOPVAC_LOG")
        .current_dir(dir.path())
        .args(["lint", "--fix", "--format", "json", "a.md", "b.md"])
        .assert()
        .code(2)
        .get_output()
        .stdout
        .clone();
    let report = report(&out);
    assert_eq!(report.codes(), ["engine-unavailable"], "{report:?}");
    assert!(
        report.notices[0].message.contains("compiled bytes"),
        "{report:?}"
    );
    let read = |doc: &str| fs::read_to_string(dir.path().join(doc)).expect("doc");
    assert_ne!(read("a.md"), fixable, "the first group's fix is written");
    assert_eq!(read("b.md"), fixable, "the refused group writes nothing");
}

/// A settings group whose `terms.allow` list would make the allowed-words placeholder of
/// `title-case-heading` longer than the PCRE2 pattern cap leaves its documents unchecked, and the
/// other groups keep their results. `--fix` writes `a.md` and the report holds it; `b.md` is
/// refused, is left as it is, and the run exits 2.
/// PR-justified: one binary run. The refusal of one group is routed to a document only at the
/// binary boundary.
#[test]
fn an_allow_list_over_the_pattern_cap_leaves_only_its_group_unchecked() {
    let dir = tempfile::tempdir().expect("tempdir");
    // 14,000 distinct four-letter words make a group of about 70,000 bytes.
    let words: Vec<String> = (0..14_000_u32)
        .map(|i| {
            let letters: String = [i / 17576, i / 676 % 26, i / 26 % 26, i % 26]
                .iter()
                .map(|&d| char::from(b'a' + u8::try_from(d).expect("a letter")))
                .collect();
            format!("\"{letters}\"")
        })
        .collect();
    fs::write(
        dir.path().join("slopvac.toml"),
        format!(
            "schema_version = 3\n\n[[overrides]]\nfiles = [\"b.md\"]\n\n[overrides.terms]\nallow = [{}]\n",
            words.join(", ")
        ),
    )
    .expect("config");
    let fixable = "We will utilize the tool in order to leverage it.\n";
    for doc in ["a.md", "b.md"] {
        fs::write(dir.path().join(doc), fixable).expect("doc");
    }
    let out = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env_remove("SLOPVAC_LOG")
        .current_dir(dir.path())
        .args(["lint", "--fix", "--format", "json", "a.md", "b.md"])
        .assert()
        .code(2)
        .get_output()
        .stdout
        .clone();
    let report: serde_json::Value = serde_json::from_slice(&out).expect("a lint report");
    let paths: Vec<&str> = report["documents"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|d| d["path"].as_str())
        .collect();
    let refused: Vec<(&str, &str)> = report["notices"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|n| Some((n["code"].as_str()?, n["path"].as_str()?)))
        .collect();
    let read = |doc: &str| fs::read_to_string(dir.path().join(doc)).expect("doc");
    assert_eq!(paths, ["a.md"], "{report}");
    assert_eq!(refused, [("lint-failed", "b.md")], "{report}");
    assert_ne!(read("a.md"), fixable, "the other group's fix is written");
    assert_eq!(read("b.md"), fixable, "the refused group writes nothing");
}

/// The byte budget holds for the run, not for each settings group, and a terms file that two
/// groups read is charged for each. Both groups read one light file and three heavy files,
/// about 9 MiB of compiled patterns, and differ in their profile. A lint of either document
/// completes, and the light pattern exempts its key. A lint of both documents compiles the
/// files for each group and passes the budget at the second: it exits 2 with
/// `engine-unavailable`.
///
/// PR-justified: three binary runs that compile about 9 MiB of patterns four times, about 2 s
/// on a debug build. It is the only test that a run charges a file that two groups read for
/// each group.
#[test]
fn heavy_two_settings_groups_that_each_fit_the_byte_budget_pass_it_together() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(
        dir.path().join("light.toml"),
        "schema_version = 3\nterms = []\n\n[[patterns]]\npattern = '\\bACME-\\d+\\b'\n",
    )
    .expect("terms");
    let mut names = vec!["\"light.toml\"".to_owned()];
    for f in 0..3 {
        let name = format!("heavy-{f}.toml");
        fs::write(dir.path().join(&name), heavy_terms(&f.to_string(), 800)).expect("terms");
        names.push(format!("\"{name}\""));
    }
    let config = format!(
        "schema_version = 3\n\n[terms]\nfiles = [{}]\n\n[[overrides]]\nfiles = [\"b.md\"]\nprofile = \"strict\"\n",
        names.join(", ")
    );
    fs::write(dir.path().join("slopvac.toml"), config).expect("config");
    for doc in ["a.md", "b.md"] {
        fs::write(dir.path().join(doc), DOC).expect("doc");
    }
    for doc in ["a.md", "b.md"] {
        let alone = lint_docs(dir.path(), &[doc], 0);
        assert_eq!(alone.codes(), Vec::<&str>::new(), "{alone:?}");
        assert_eq!(alone.matches_of(RULE), ["PLAT-2001"], "{alone:?}");
    }
    let both = lint_docs(dir.path(), &["a.md", "b.md"], 2);
    assert_eq!(both.codes(), ["engine-unavailable"], "{both:?}");
    assert!(
        both.notices[0].message.contains("compiled bytes"),
        "{both:?}"
    );
}

/// A slow pattern, a nested repeat, loads and exempts what it matches. The run completes with
/// its exit code unchanged and one `term-pattern-slow` warning that names the pattern and its
/// terms file, once for the run though two settings groups read the file.
#[test]
fn a_slow_pattern_warns_once_per_run_and_the_run_completes() {
    let dir = project(&owned(&[r"\bOK-\d+\b", r"\b(?:ACME-\d+)+\b"]));
    fs::write(
        dir.path().join("slopvac.toml"),
        "schema_version = 3\n\n[[overrides]]\nfiles = [\"b.md\"]\nprofile = \"strict\"\n",
    )
    .expect("config");
    fs::write(dir.path().join("b.md"), DOC).expect("doc");
    let report = lint_docs(dir.path(), &["doc.md", "b.md"], 0);
    assert_eq!(report.summary.documents, 2, "{report:?}");
    assert_eq!(report.codes(), ["term-pattern-slow"], "{report:?}");
    let notice = &report.notices[0];
    assert_eq!(notice.level, "warning", "{report:?}");
    assert_eq!(
        notice.path.as_deref(),
        Some(".slopvac/terms.toml"),
        "{report:?}"
    );
    assert!(
        notice
            .message
            .contains("terms pattern 2 of .slopvac/terms.toml has a nested repeat"),
        "{report:?}"
    );
    assert_eq!(
        report.matches_of(RULE),
        ["PLAT-2001", "PLAT-2001"],
        "{report:?}"
    );
}

/// A pattern whose search retries a scan at every start position spends the work budget of a
/// document of 64 KiB of letters: the document is not checked, the run exits 2, and the
/// refusal names the pattern and its terms file under the `term-pattern-work` budget. The
/// outcome is asserted, never a time.
#[test]
fn heavy_a_catastrophic_pattern_leaves_the_document_unchecked() {
    let dir = project(&owned(&[r"(*NO_JIT)(*NO_START_OPT)[a-z]*[!?]"]));
    let doc = format!("# Notes\n\nThe key ACME-1042 {}\n", "a".repeat(65_536));
    fs::write(dir.path().join("doc.md"), doc).expect("doc");
    let report = lint(dir.path(), 2);
    assert_eq!(report.codes(), ["context-budget-exceeded"], "{report:?}");
    let notice = &report.notices[0];
    assert!(
        notice
            .message
            .contains("terms pattern 1 of .slopvac/terms.toml spent the work budget"),
        "{report:?}"
    );
    let data = notice.data.as_ref().expect("budget data");
    assert_eq!(data["budget"], "term-pattern-work", "{report:?}");
    assert_eq!(report.matches_of(RULE), Vec::<&str>::new(), "{report:?}");
}

/// `slopvac terms list` and `terms check` read the terms files that `lint` reads, and warn of
/// a slow pattern on stderr under the same `term-pattern-slow` code, once each, with the exit
/// code of the command unchanged.
#[rstest]
#[case::list(&["terms", "list"])]
#[case::check(&["terms", "check", "doc.md"])]
fn a_terms_command_warns_of_a_slow_pattern(#[case] args: &[&str]) {
    let dir = project(&owned(&[r"\b(?:ACME-\d+)+\b"]));
    let assert = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env_remove("SLOPVAC_LOG")
        .current_dir(dir.path())
        .args(args)
        .assert();
    let output = assert.get_output();
    let stderr = String::from_utf8_lossy(&output.stderr);
    let warning =
        "warning[term-pattern-slow]: terms pattern 1 of .slopvac/terms.toml has a nested repeat";
    assert_eq!(stderr.matches(warning).count(), 1, "{stderr}");
    assert_eq!(output.status.code(), Some(0), "{stderr}");
}

/// Run `slopvac` with `args` in `dir` and return its exit code and stderr.
fn run_slopvac(dir: &Path, args: &[&str]) -> (Option<i32>, String) {
    let (code, _, stderr) = run_slopvac_out(dir, args);
    (code, stderr)
}

/// Run `slopvac` with `args` in `dir` and return its exit code, stdout and stderr.
fn run_slopvac_out(dir: &Path, args: &[&str]) -> (Option<i32>, String, String) {
    let assert = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env_remove("SLOPVAC_LOG")
        .current_dir(dir)
        .args(args)
        .assert();
    let output = assert.get_output();
    (
        output.status.code(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

/// The `terms` commands that only read compile each pattern of the terms files they read as
/// `lint` does, and refuse a pattern that `lint` refuses: the command exits 2 with the
/// `terms-entry` code of the `terms` command and prints nothing on stdout. `check` reads the
/// files of each document's own settings group, here the file of an override.
#[rstest]
#[case::list(&["terms", "list"])]
#[case::search(&["terms", "search", "acme"])]
#[case::check(&["terms", "check", "doc.md"])]
#[case::suggest(&["terms", "suggest", "doc.md"])]
#[case::check_override(&["terms", "check", "b.md"])]
fn a_read_only_terms_command_refuses_a_pattern_lint_refuses(#[case] args: &[&str]) {
    let override_only = args.last() == Some(&"b.md");
    let dir = project(&owned(if override_only { &[] } else { &["ACME-("] }));
    if override_only {
        fs::write(
            dir.path().join("slopvac.toml"),
            "schema_version = 3\n\n[[overrides]]\nfiles = [\"b.md\"]\n\n[overrides.terms]\nfiles = [\"bad.toml\"]\n",
        )
        .expect("config");
        fs::write(
            dir.path().join("bad.toml"),
            "schema_version = 3\nterms = []\n\n[[patterns]]\npattern = '(?:ACME-\\d+)?'\n",
        )
        .expect("terms");
        fs::write(dir.path().join("b.md"), DOC).expect("doc");
    }
    let (code, stdout, stderr) = run_slopvac_out(dir.path(), args);
    assert_eq!(code, Some(2), "{stderr}");
    assert_eq!(stdout, "", "{stderr}");
    assert!(stderr.starts_with("error[terms-entry]: "), "{stderr}");
}

/// `terms list --patterns` lists each pattern of the terms files it reads, one row each: the
/// pattern, its description or `-`, and its terms file. Each field is escaped as one line: a
/// backslash is doubled and a tab, a line separator or a bidi control becomes `\u{..}`, so a
/// real tab and a written `\t` differ and each row has three fields.
#[test]
fn terms_list_patterns_lists_each_pattern_with_its_file() {
    let dir = project(&owned(&[r"\bACME-\d+\b"]));
    fs::write(
        dir.path().join("more.toml"),
        "schema_version = 3\nterms = []\n\n[[patterns]]\npattern = \"\\\\bPLAT\\t\\\\d+\"\ndescription = \"platform\\u2028keys\\u202E\"\n\n[[patterns]]\npattern = '\\bPLAT\\t\\d+'\n",
    )
    .expect("terms");
    fs::write(
        dir.path().join("slopvac.toml"),
        "schema_version = 3\n\n[terms]\nfiles = [\".slopvac/terms.toml\", \"more.toml\"]\n",
    )
    .expect("config");
    let (code, stdout, stderr) = run_slopvac_out(dir.path(), &["terms", "list", "--patterns"]);
    assert_eq!(code, Some(0), "{stderr}");
    let rows: Vec<Vec<&str>> = stdout.lines().map(|l| l.split('\t').collect()).collect();
    assert_eq!(
        rows,
        [
            vec![r"\\bACME-\\d+\\b", "-", ".slopvac/terms.toml"],
            vec![
                r"\\bPLAT\u{9}\\d+",
                r"platform\u{2028}keys\u{202e}",
                "more.toml"
            ],
            vec![r"\\bPLAT\\t\\d+", "-", "more.toml"],
        ],
        "{stdout}"
    );
}

/// `terms list --patterns` stages its rows until every file passes, and refuses rows over 64 MiB
/// in all before it prints any. One terms file under its 1 MiB cap holds a description of tabs,
/// which each escape to five bytes, and the command reads it fourteen times.
#[test]
fn heavy_terms_list_patterns_refuses_rows_over_the_cap_before_any_output() {
    let dir = project(&owned(&[]));
    let tabs = "\t".repeat(1_000_000);
    fs::write(
        dir.path().join("big.toml"),
        format!("schema_version = 3\nterms = []\n\n[[patterns]]\npattern = 'x'\ndescription = \"{tabs}\"\n"),
    )
    .expect("terms");
    let mut args = vec!["terms", "list", "--patterns"];
    for _ in 0..14 {
        args.extend(["--files", "big.toml"]);
    }
    let (code, stdout, stderr) = run_slopvac_out(dir.path(), &args);
    assert_eq!(code, Some(2), "{stderr}");
    assert!(stdout.is_empty(), "{} bytes on stdout", stdout.len());
    assert!(
        stderr.starts_with("error[terms-patterns-too-large]: big.toml "),
        "{stderr}"
    );
}

/// `terms add` warns of a slow pattern of the file it changed, from the text it wrote under
/// its lock, once.
#[test]
fn terms_add_warns_of_a_slow_pattern_of_the_file_it_wrote() {
    let dir = project(&owned(&[r"\b(?:ACME-\d+)+\b"]));
    let (code, stderr) = run_slopvac(dir.path(), &["terms", "add", "Zorblax"]);
    assert_eq!(code, Some(0), "{stderr}");
    let warning =
        "warning[term-pattern-slow]: terms pattern 1 of .slopvac/terms.toml has a nested repeat";
    assert_eq!(stderr.matches(warning).count(), 1, "{stderr}");
}

/// A default terms file that leads out of the project is refused before `terms add` reads it,
/// so no warning comes from the file outside.
#[cfg(unix)]
#[test]
fn terms_add_refuses_a_default_file_outside_the_project_without_a_warning_from_it() {
    let dir = tempfile::tempdir().expect("tempdir");
    let outside = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("slopvac.toml"), "schema_version = 3\n").expect("config");
    let target = outside.path().join("terms.toml");
    fs::write(
        &target,
        "schema_version = 3\nterms = []\n\n[[patterns]]\npattern = '\\b(?:ACME-\\d+)+\\b'\n",
    )
    .expect("terms");
    fs::create_dir_all(dir.path().join(".slopvac")).expect("mkdir");
    std::os::unix::fs::symlink(&target, dir.path().join(".slopvac/terms.toml")).expect("link");
    let before = fs::read_to_string(&target).expect("terms");
    let (code, stderr) = run_slopvac(dir.path(), &["terms", "add", "Zorblax"]);
    assert_eq!(code, Some(2), "{stderr}");
    assert!(!stderr.contains("term-pattern-slow"), "{stderr}");
    assert_eq!(fs::read_to_string(&target).expect("terms"), before);
}

/// A change refuses a terms file whose pattern the engine refuses, with the code `terms list`
/// gives it, and leaves the file as it was: `lint` could not load it either way (bead
/// slopvac-8l4.23.177.152).
#[rstest]
#[case::add(&["terms", "add", "Zephyr"])]
#[case::remove(&["terms", "remove", "Zephyr"])]
#[case::import(&["terms", "import", "--from", "vale", "accept.txt"])]
fn a_change_refuses_a_file_with_a_refused_pattern(#[case] args: &[&str]) {
    let dir = project(&owned(&["ACME-("]));
    fs::write(dir.path().join("accept.txt"), "Zephyr\n").expect("accept");
    let before = fs::read(dir.path().join(".slopvac/terms.toml")).expect("terms");
    let out = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env_remove("SLOPVAC_LOG")
        .current_dir(dir.path())
        .args(args)
        .assert()
        .code(2)
        .get_output()
        .stderr
        .clone();
    let stderr = String::from_utf8_lossy(&out);
    assert!(stderr.starts_with("error[terms-entry]:"), "{stderr}");
    let after = fs::read(dir.path().join(".slopvac/terms.toml")).expect("terms");
    assert_eq!(after, before);
}
