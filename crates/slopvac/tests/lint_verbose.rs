//! `slopvac lint --verbose` in the human formats: the category table under each document.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use std::time::Duration;

use snapbox::cmd::{Command, cargo_bin};

const SLOPPY: &str = "# Title\n\nWe leverage a robust, seamless solution to delve into the data. It is important to note that this is a game-changer.\n";
const CLEAN: &str = "# Title\n\nThe cat sat on the mat.\n";

/// Run `lint` with `args` over `bad.md` (findings in one category) and `ok.md` (none), and
/// return the exit code and stdout.
fn lint(args: &[&str]) -> (Option<i32>, String) {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::write(dir.path().join("bad.md"), SLOPPY).expect("bad.md");
    std::fs::write(dir.path().join("ok.md"), CLEAN).expect("ok.md");
    let out = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env_remove("SLOPVAC_LOG")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir.path())
        .timeout(Duration::from_secs(60))
        .arg("lint")
        .args(args)
        .args(["bad.md", "ok.md"])
        .assert();
    let out = out.get_output();
    (
        out.status.code(),
        String::from_utf8(out.stdout.clone()).expect("utf8 stdout"),
    )
}

/// The rows that a document's category table prints, as `(category, row text)` in print order.
fn rows<'a>(out: &'a str, path: &str) -> Vec<(&'a str, &'a str)> {
    out.lines()
        .filter_map(|l| {
            let rest = l
                .strip_prefix(path)?
                .strip_prefix(": ")
                .unwrap_or(l.strip_prefix(path)?.trim_start());
            let name = rest.split([':', ' ']).next()?;
            rest.contains(" per 100 words, score ").then_some((name, l))
        })
        .collect()
}

/// The table has every category of the document, sorted by name, zero rows included.
fn assert_table(out: &str, path: &str, category_count: usize) {
    let table = rows(out, path);
    assert_eq!(table.len(), category_count, "{out}");
    let names: Vec<&str> = table.iter().map(|r| r.0).collect();
    let mut sorted = names.clone();
    sorted.sort_unstable();
    assert_eq!(names, sorted, "{out}");
}

fn line_of(out: &str, needle: &str) -> usize {
    out.lines()
        .position(|l| l.contains(needle))
        .unwrap_or_else(|| panic!("no `{needle}` in {out}"))
}

const ZERO: &str = "0 findings, 0 errors, 0 warnings, 0.00 per 100 words, score 100.0";

#[test]
fn text_verbose_prints_each_documents_table_between_its_findings_and_its_summary() {
    let (code, out) = lint(&["--format", "text", "--verbose"]);
    assert_eq!(code, Some(1));
    assert_table(&out, "bad.md", 29);
    assert_table(&out, "ok.md", 29);
    // A category with findings in one document only: its row differs per document.
    assert!(
        out.contains("bad.md: prose-inflation: 5 findings, 5 errors, 0 warnings, 0.00 per 100 words, score 0.0\n"),
        "{out}"
    );
    assert!(out.contains("bad.md: prose-craft: 2 findings, 0 errors, 2 warnings, 0.00 per 100 words, score 80.0\n"), "{out}");
    assert!(
        out.contains(&format!("ok.md: prose-inflation: {ZERO}\n")),
        "{out}"
    );
    assert!(
        out.contains(&format!("bad.md: ai-residue: {ZERO}\n")),
        "{out}"
    );
    // Placement: findings, then the table, then the document's summary line, then the next document.
    let last_finding = line_of(&out, "bad.md:3:65 ");
    let first_row = line_of(&out, "bad.md: ai-residue: ");
    let last_row = line_of(&out, "bad.md: terms: ");
    let summary = line_of(&out, "bad.md: FAIL score 0.0");
    let next = line_of(&out, "ok.md: ai-residue: ");
    assert!(
        last_finding < first_row && last_row < summary && summary < next,
        "{out}"
    );
    assert_eq!(last_row - first_row, 28, "{out}");
    assert_eq!(line_of(&out, "ok.md: PASS score 100.0") - next, 29, "{out}");
}

#[test]
fn text_default_output_has_no_table() {
    let (code, out) = lint(&["--format", "text"]);
    assert_eq!(code, Some(1));
    assert!(!out.contains("per 100 words"), "{out}");
    let tail: Vec<&str> = out
        .lines()
        .skip_while(|l| !l.starts_with("bad.md: FAIL"))
        .collect();
    assert_eq!(
        tail,
        [
            "bad.md: FAIL score 0.0",
            "bad.md: 7 error(s), limit 0",
            "bad.md: score 0.0, minimum 70.0",
            "ok.md: PASS score 100.0",
            "2 documents, 9 findings (7 errors, 2 warnings, 0 suggestions), score 24.1: FAIL",
        ]
    );
}

#[rstest::rstest]
#[case::pretty("pretty")]
#[case::full("full")]
fn pretty_and_full_verbose_print_each_documents_table_under_its_findings(#[case] format: &str) {
    let (code, out) = lint(&["--format", format, "--verbose"]);
    assert_eq!(code, Some(1));
    let bad = out.find("bad.md  9 findings").expect("bad header");
    let ok = out.find("ok.md  0 findings").expect("ok header");
    assert!(bad < ok, "{out}");
    let (first, second) = out.split_at(ok);
    let count = |part: &str| {
        part.lines()
            .filter(|l| l.contains(" per 100 words, score "))
            .count()
    };
    assert_eq!(count(first), 29, "{out}");
    assert_eq!(count(second), 29, "{out}");
    assert!(
        first.contains(
            "\nprose-inflation  5 findings, 5 errors, 0 warnings, 0.00 per 100 words, score 0.0\n"
        ),
        "{out}"
    );
    assert!(
        second.contains(&format!(
            "\nprose-inflation  0 findings, 0 errors, 0 warnings, 0.00 per 100 words, score 100.0\n"
        )),
        "{out}"
    );
    assert!(
        line_of(first, "3:104") < line_of(first, "ai-residue  "),
        "{out}"
    );
    assert!(
        line_of(first, "terms  ") < line_of(first, "7 error(s)"),
        "{out}"
    );
    assert!(
        !lint(&["--format", format]).1.contains("per 100 words"),
        "the default run prints no table"
    );
}
